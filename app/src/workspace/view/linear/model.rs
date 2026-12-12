//! App-wide Linear state shared by every window's panel: the client registration, the signed-in
//! tokens and the last fetched issues. Polls only while at least one panel is visible.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use blocking::unblock;
use instant::Instant;
use warp_core::user_preferences::GetUserPreferences as _;
use warpui::r#async::{SpawnedFutureHandle, Timer};
use warpui::{Entity, EntityId, ModelContext, SingletonEntity};
use warpui_extras::secure_storage::{self, AppContextExt as _};

use super::issues::{self, Snapshot};
use super::list::FetchOrder;
use super::mcp::McpError;
use super::oauth::{self, CallbackListener, ClientRegistration, OAuthError, Pkce, TokenSet};

const POLL_INTERVAL: Duration = Duration::from_secs(60);
/// Secure-storage key, inside WarpOss's own service namespace.
const TOKENS_KEY: &str = "LinearMcpTokens";
/// Private user preferences key. A public client's registration isn't a secret.
const REGISTRATION_KEY: &str = "LinearMcpClientRegistration";
/// Left by the earlier api.linear.app sign-in, which needed the user's own OAuth app.
const LEGACY_TOKENS_KEY: &str = "LinearOAuthTokens";
const LEGACY_CLIENT_ID_KEY: &str = "LinearOAuthClientId";
const REGISTRATION_REJECTED: &str =
    "Linear no longer recognises Warp's app registration. Connect again.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthPhase {
    SignedOut,
    SigningIn,
    SignedIn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadPhase {
    Idle,
    Loading,
    Loaded,
    Failed(String),
}

pub enum LinearModelEvent {
    Changed,
}

/// Why a fetch didn't produce issues.
enum FetchFailure {
    /// The tokens were rejected and couldn't be refreshed.
    SignedOut,
    /// The client registration was rejected, so the next Connect must register again.
    InvalidClient,
    Error(String),
}

struct FetchOutcome {
    /// New tokens, when the fetch had to refresh them.
    refreshed: Option<TokenSet>,
    result: Result<Snapshot, FetchFailure>,
}

pub struct LinearModel {
    client: Arc<http_client::Client>,
    registration: Option<ClientRegistration>,
    tokens: Option<TokenSet>,
    auth: AuthPhase,
    /// Set while signing in; the listener thread stops when it flips.
    sign_in_cancel: Option<Arc<AtomicBool>>,
    auth_error: Option<String>,
    snapshot: Option<Arc<Snapshot>>,
    load: LoadPhase,
    fetch_in_flight: bool,
    last_updated: Option<Instant>,
    /// Bumped on every sign-in and sign-out so late results from an older session are dropped.
    generation: u64,
    visible_panels: HashSet<EntityId>,
    poll_task: Option<SpawnedFutureHandle>,
    /// The timestamp the panel's sort order wants pages fetched by.
    fetch_order: FetchOrder,
}

impl Entity for LinearModel {
    type Event = LinearModelEvent;
}

impl SingletonEntity for LinearModel {}

impl LinearModel {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        remove_legacy_items(ctx);
        let registration = load_registration(ctx);
        let tokens = registration.as_ref().and_then(|_| load_tokens(ctx));
        let auth = if tokens.is_some() {
            AuthPhase::SignedIn
        } else {
            AuthPhase::SignedOut
        };
        Self {
            client: Arc::new(http_client::Client::new_external()),
            registration,
            tokens,
            auth,
            sign_in_cancel: None,
            auth_error: None,
            snapshot: None,
            load: LoadPhase::Idle,
            fetch_in_flight: false,
            last_updated: None,
            generation: 0,
            visible_panels: HashSet::new(),
            poll_task: None,
            fetch_order: FetchOrder::default(),
        }
    }

    pub fn auth(&self) -> &AuthPhase {
        &self.auth
    }

    pub fn auth_error(&self) -> Option<&str> {
        self.auth_error.as_deref()
    }

    pub fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        self.snapshot.as_ref()
    }

    pub fn load(&self) -> &LoadPhase {
        &self.load
    }

    pub fn last_updated(&self) -> Option<Instant> {
        self.last_updated
    }

    /// Registers or unregisters a visible panel. Becoming visible refreshes right away.
    pub fn set_panel_visible(
        &mut self,
        view_id: EntityId,
        is_visible: bool,
        ctx: &mut ModelContext<Self>,
    ) {
        let was_visible = !self.visible_panels.is_empty();
        if is_visible {
            self.visible_panels.insert(view_id);
        } else {
            self.visible_panels.remove(&view_id);
        }
        match (was_visible, self.visible_panels.is_empty()) {
            (false, false) => self.refresh(ctx),
            (true, true) => {
                if let Some(task) = self.poll_task.take() {
                    task.abort();
                }
            }
            (true, false) | (false, true) => {}
        }
    }

    /// Refetches when the sort order needs pages ordered by a different timestamp.
    pub fn set_fetch_order(&mut self, order: FetchOrder, ctx: &mut ModelContext<Self>) {
        if self.fetch_order == order {
            return;
        }
        self.fetch_order = order;
        // A fetch in flight with the old order refetches when it lands.
        self.refresh(ctx);
    }

    /// Registers Warp with Linear if needed, opens Linear's consent page and waits on the
    /// loopback port for the browser to return.
    pub fn sign_in(&mut self, ctx: &mut ModelContext<Self>) {
        if self.auth == AuthPhase::SigningIn {
            return;
        }
        let listener = match CallbackListener::bind() {
            Ok(listener) => listener,
            Err(err) => {
                self.auth_error = Some(sentence(&err.to_string()));
                ctx.emit(LinearModelEvent::Changed);
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.sign_in_cancel = Some(cancel.clone());
        self.auth = AuthPhase::SigningIn;
        self.auth_error = None;
        self.generation += 1;
        let generation = self.generation;
        ctx.emit(LinearModelEvent::Changed);

        match self
            .registration
            .clone()
            .filter(ClientRegistration::is_current)
        {
            Some(registration) => self.authorize(registration, listener, cancel, ctx),
            None => {
                let client = self.client.clone();
                ctx.spawn(
                    async move { oauth::register_client(&client).await },
                    move |me, result, ctx| {
                        if generation != me.generation {
                            return;
                        }
                        match result {
                            Ok(registration) => {
                                me.store_registration(Some(registration.clone()), ctx);
                                me.authorize(registration, listener, cancel, ctx);
                            }
                            Err(err) => me.on_sign_in_finished(generation, Err(err), ctx),
                        }
                    },
                );
            }
        }
    }

    fn authorize(
        &mut self,
        registration: ClientRegistration,
        listener: CallbackListener,
        cancel: Arc<AtomicBool>,
        ctx: &mut ModelContext<Self>,
    ) {
        let pkce = Pkce::generate();
        let state = oauth::random_state();
        ctx.open_url(&oauth::authorize_url(
            &registration.client_id,
            &state,
            &pkce.challenge,
        ));
        let generation = self.generation;
        let client = self.client.clone();
        ctx.spawn(
            async move {
                let code = unblock(move || {
                    listener.wait_for_code(&state, oauth::CALLBACK_TIMEOUT, &cancel)
                })
                .await?;
                oauth::exchange_code(&client, &registration.client_id, &code, &pkce.verifier).await
            },
            move |me, result, ctx| me.on_sign_in_finished(generation, result, ctx),
        );
    }

    pub fn cancel_sign_in(&mut self, ctx: &mut ModelContext<Self>) {
        if self.auth != AuthPhase::SigningIn {
            return;
        }
        if let Some(cancel) = self.sign_in_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.generation += 1;
        self.auth = AuthPhase::SignedOut;
        ctx.emit(LinearModelEvent::Changed);
    }

    fn on_sign_in_finished(
        &mut self,
        generation: u64,
        result: Result<TokenSet, OAuthError>,
        ctx: &mut ModelContext<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        self.sign_in_cancel = None;
        match result {
            Ok(tokens) => {
                self.store_tokens(Some(tokens), ctx);
                self.auth = AuthPhase::SignedIn;
                self.auth_error = None;
                self.refresh(ctx);
            }
            Err(err) => {
                self.auth = AuthPhase::SignedOut;
                self.auth_error = match err {
                    OAuthError::Cancelled => None,
                    OAuthError::InvalidClient => {
                        self.store_registration(None, ctx);
                        Some(REGISTRATION_REJECTED.to_string())
                    }
                    OAuthError::PortInUse
                    | OAuthError::Listener(_)
                    | OAuthError::TimedOut
                    | OAuthError::Callback(_)
                    | OAuthError::Http(_)
                    | OAuthError::InvalidGrant
                    | OAuthError::Status(_)
                    | OAuthError::Malformed(_) => Some(sentence(&err.to_string())),
                };
            }
        }
        ctx.emit(LinearModelEvent::Changed);
    }

    /// Deletes the stored tokens and revokes them with Linear.
    pub fn sign_out(&mut self, ctx: &mut ModelContext<Self>) {
        if let (Some(tokens), Some(registration)) = (self.tokens.clone(), &self.registration) {
            let client = self.client.clone();
            let client_id = registration.client_id.clone();
            ctx.spawn(
                async move { oauth::revoke(&client, &client_id, &tokens).await },
                |_, (), _| {},
            );
        }
        self.reset_session(None, ctx);
    }

    fn reset_session(&mut self, auth_error: Option<String>, ctx: &mut ModelContext<Self>) {
        self.store_tokens(None, ctx);
        self.generation += 1;
        self.auth = AuthPhase::SignedOut;
        self.auth_error = auth_error;
        self.snapshot = None;
        self.load = LoadPhase::Idle;
        self.last_updated = None;
        if let Some(task) = self.poll_task.take() {
            task.abort();
        }
        ctx.emit(LinearModelEvent::Changed);
    }

    pub fn refresh(&mut self, ctx: &mut ModelContext<Self>) {
        if self.fetch_in_flight {
            return;
        }
        let Some(tokens) = self.tokens.clone() else {
            return;
        };
        if let Some(task) = self.poll_task.take() {
            task.abort();
        }
        self.fetch_in_flight = true;
        self.load = LoadPhase::Loading;
        ctx.emit(LinearModelEvent::Changed);

        let generation = self.generation;
        let client = self.client.clone();
        let client_id = self
            .registration
            .as_ref()
            .map(|registration| registration.client_id.clone());
        let order = self.fetch_order;
        ctx.spawn(
            async move { fetch(&client, client_id.as_deref(), tokens, order).await },
            move |me, outcome, ctx| me.on_fetched(generation, outcome, ctx),
        );
    }

    fn on_fetched(&mut self, generation: u64, outcome: FetchOutcome, ctx: &mut ModelContext<Self>) {
        self.fetch_in_flight = false;
        if generation != self.generation {
            // A sign-in that finished while this stale fetch ran skipped its own refresh.
            if self.auth == AuthPhase::SignedIn {
                self.refresh(ctx);
            }
            return;
        }
        if let Some(tokens) = outcome.refreshed {
            self.store_tokens(Some(tokens), ctx);
        }
        match outcome.result {
            Ok(snapshot) => {
                let order_changed = snapshot.order != self.fetch_order;
                self.snapshot = Some(Arc::new(snapshot));
                self.load = LoadPhase::Loaded;
                self.last_updated = Some(Instant::now());
                if order_changed {
                    self.refresh(ctx);
                    return;
                }
            }
            Err(FetchFailure::SignedOut) => {
                self.reset_session(
                    Some("Your Linear session expired. Connect again.".to_string()),
                    ctx,
                );
                return;
            }
            Err(FetchFailure::InvalidClient) => {
                self.store_registration(None, ctx);
                self.reset_session(Some(REGISTRATION_REJECTED.to_string()), ctx);
                return;
            }
            Err(FetchFailure::Error(message)) => {
                self.load = LoadPhase::Failed(sentence(&message));
            }
        }
        ctx.emit(LinearModelEvent::Changed);
        if !self.visible_panels.is_empty() {
            self.poll_task = Some(ctx.spawn(Timer::after(POLL_INTERVAL), |me, _, ctx| {
                me.poll_task = None;
                if !me.visible_panels.is_empty() {
                    me.refresh(ctx);
                }
            }));
        }
    }

    fn store_registration(
        &mut self,
        registration: Option<ClientRegistration>,
        ctx: &mut ModelContext<Self>,
    ) {
        let preferences = ctx.private_user_preferences();
        let result = match &registration {
            Some(registration) => match serde_json::to_string(registration) {
                Ok(json) => preferences.write_value(REGISTRATION_KEY, json),
                Err(err) => {
                    log::warn!("Failed to serialize the Linear client registration: {err}");
                    Ok(())
                }
            },
            None => preferences.remove_value(REGISTRATION_KEY),
        };
        if let Err(err) = result {
            log::warn!("Failed to update the Linear client registration: {err}");
        }
        self.registration = registration;
    }

    fn store_tokens(&mut self, tokens: Option<TokenSet>, ctx: &mut ModelContext<Self>) {
        let result = match &tokens {
            Some(tokens) => match serde_json::to_string(tokens) {
                Ok(json) => ctx.secure_storage().write_value(TOKENS_KEY, &json),
                Err(err) => {
                    log::warn!("Failed to serialize the Linear tokens: {err}");
                    Ok(())
                }
            },
            None => match ctx.secure_storage().remove_value(TOKENS_KEY) {
                Err(secure_storage::Error::NotFound) => Ok(()),
                result => result,
            },
        };
        if let Err(err) = result {
            log::warn!("Failed to update the stored Linear tokens: {err}");
        }
        self.tokens = tokens;
    }
}

fn load_registration(ctx: &ModelContext<LinearModel>) -> Option<ClientRegistration> {
    match ctx.private_user_preferences().read_value(REGISTRATION_KEY) {
        Ok(json) => serde_json::from_str(json.as_deref()?)
            .inspect_err(|_| log::warn!("Ignoring an unreadable Linear client registration"))
            .ok(),
        Err(err) => {
            log::warn!("Failed to read the Linear client registration: {err}");
            None
        }
    }
}

fn remove_legacy_items(ctx: &ModelContext<LinearModel>) {
    match ctx.secure_storage().remove_value(LEGACY_TOKENS_KEY) {
        Ok(()) | Err(secure_storage::Error::NotFound) => {}
        Err(err) => log::warn!("Failed to remove the old Linear tokens: {err}"),
    }
    if let Err(err) = ctx
        .private_user_preferences()
        .remove_value(LEGACY_CLIENT_ID_KEY)
    {
        log::warn!("Failed to remove the old Linear client ID: {err}");
    }
}

fn load_tokens(ctx: &ModelContext<LinearModel>) -> Option<TokenSet> {
    match ctx.secure_storage().read_value(TOKENS_KEY) {
        Ok(json) => serde_json::from_str(&json)
            .inspect_err(|_| log::warn!("Ignoring unreadable stored Linear tokens"))
            .ok(),
        Err(secure_storage::Error::NotFound) => None,
        Err(err) => {
            log::warn!("Failed to read the stored Linear tokens: {err}");
            None
        }
    }
}

/// Refreshes the access token when it is about to expire or is rejected, then fetches.
async fn fetch(
    client: &http_client::Client,
    client_id: Option<&str>,
    tokens: TokenSet,
    order: FetchOrder,
) -> FetchOutcome {
    let mut tokens = tokens;
    let mut refreshed = None;
    if tokens.expires_soon(chrono::Utc::now().timestamp()) {
        match refresh_tokens(client, client_id, &tokens).await {
            Ok(new_tokens) => {
                tokens = new_tokens.clone();
                refreshed = Some(new_tokens);
            }
            Err(failure) => {
                return FetchOutcome {
                    refreshed: None,
                    result: Err(failure),
                };
            }
        }
    }
    let result = match issues::fetch_assigned_issues(client, &tokens.access_token, order).await {
        Err(McpError::Unauthorized) if refreshed.is_none() => {
            match refresh_tokens(client, client_id, &tokens).await {
                Ok(new_tokens) => {
                    let result =
                        issues::fetch_assigned_issues(client, &new_tokens.access_token, order)
                            .await;
                    refreshed = Some(new_tokens);
                    result
                }
                Err(failure) => {
                    return FetchOutcome {
                        refreshed: None,
                        result: Err(failure),
                    };
                }
            }
        }
        result => result,
    };
    FetchOutcome {
        refreshed,
        result: result.map_err(|err| match err {
            McpError::Unauthorized => FetchFailure::SignedOut,
            McpError::Http(_)
            | McpError::Status(_)
            | McpError::Rpc(_)
            | McpError::Tool(..)
            | McpError::Malformed(_) => FetchFailure::Error(err.to_string()),
        }),
    }
}

async fn refresh_tokens(
    client: &http_client::Client,
    client_id: Option<&str>,
    tokens: &TokenSet,
) -> Result<TokenSet, FetchFailure> {
    let (Some(client_id), Some(refresh_token)) = (client_id, &tokens.refresh_token) else {
        return Err(FetchFailure::SignedOut);
    };
    oauth::refresh(client, client_id, refresh_token)
        .await
        .map_err(|err| match err {
            OAuthError::InvalidGrant | OAuthError::Status(400 | 401) => FetchFailure::SignedOut,
            OAuthError::InvalidClient => FetchFailure::InvalidClient,
            OAuthError::PortInUse
            | OAuthError::Listener(_)
            | OAuthError::TimedOut
            | OAuthError::Cancelled
            | OAuthError::Callback(_)
            | OAuthError::Http(_)
            | OAuthError::Status(_)
            | OAuthError::Malformed(_) => FetchFailure::Error(err.to_string()),
        })
}

/// Error text from `thiserror` is lowercase without a full stop; the panel shows sentences.
fn sentence(message: &str) -> String {
    let mut chars = message.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut sentence: String = first.to_uppercase().chain(chars).collect();
    if !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    sentence
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
