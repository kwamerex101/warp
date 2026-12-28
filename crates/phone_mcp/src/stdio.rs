//! Serving the MCP server over the process's stdin and stdout.

use anyhow::Context as _;
use rmcp::{ServerHandler, ServiceExt as _};
use tokio::io::AsyncWrite;

use crate::{PhoneMcpConfig, PhoneMcpServer};

/// Serves phone tools over MCP on stdin and stdout until the client disconnects or the process is
/// asked to terminate.
pub fn run_stdio(config: PhoneMcpConfig) -> anyhow::Result<()> {
    serve_stdio(PhoneMcpServer::new(config), "phone")
}

/// Serves `server` over MCP on stdin and stdout until the client disconnects or the process is
/// asked to terminate. `label` names the server in error and log messages.
pub fn serve_stdio<S: ServerHandler>(server: S, label: &'static str) -> anyhow::Result<()> {
    let protocol_output = protocol_output()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .with_context(|| format!("Failed to start the {label} MCP runtime"))?;
    let result = runtime.block_on(serve(server, label, protocol_output));
    // Reading stdin blocks a runtime thread that can't be cancelled, so don't wait for it.
    runtime.shutdown_background();
    result
}

async fn serve<S: ServerHandler>(
    server: S,
    label: &'static str,
    output: impl AsyncWrite + Send + Unpin + 'static,
) -> anyhow::Result<()> {
    let running = server
        .serve((tokio::io::stdin(), output))
        .await
        .with_context(|| format!("Failed to initialize the {label} MCP session"))?;
    tokio::select! {
        quit_reason = running.waiting() => quit_reason
            .map(|quit_reason| log::info!("The {label} MCP session ended: {quit_reason:?}"))
            .with_context(|| format!("The {label} MCP session failed")),
        () = shutdown_signal() => {
            log::info!("The {label} MCP server received a shutdown signal");
            Ok(())
        }
    }
}

/// Returns the stream to write protocol messages to, after redirecting stdout to stderr so that
/// stray output from this process or its children can't corrupt the protocol stream.
#[cfg(unix)]
fn protocol_output() -> anyhow::Result<tokio::fs::File> {
    use std::os::fd::FromRawFd as _;

    // SAFETY: duplicating and redirecting the standard descriptors has no memory-safety
    // preconditions. `F_DUPFD_CLOEXEC` keeps child processes from inheriting the protocol stream.
    let protocol_fd = unsafe { libc::fcntl(libc::STDOUT_FILENO, libc::F_DUPFD_CLOEXEC, 3) };
    if protocol_fd < 0 {
        return Err(std::io::Error::last_os_error()).context("Failed to duplicate stdout");
    }
    // SAFETY: as above.
    if unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
        return Err(std::io::Error::last_os_error()).context("Failed to redirect stdout");
    }
    // SAFETY: `protocol_fd` is a newly duplicated descriptor that nothing else owns.
    let file = unsafe { std::fs::File::from_raw_fd(protocol_fd) };
    Ok(tokio::fs::File::from_std(file))
}

#[cfg(not(unix))]
fn protocol_output() -> anyhow::Result<tokio::io::Stdout> {
    Ok(tokio::io::stdout())
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    async fn received(kind: SignalKind) {
        match signal(kind) {
            Ok(mut signals) => {
                let _ = signals.recv().await;
            }
            Err(error) => {
                log::warn!("Failed to listen for {kind:?}: {error}");
                std::future::pending::<()>().await;
            }
        }
    }

    // A hangup arrives when the terminal the harness runs in closes.
    tokio::select! {
        () = received(SignalKind::terminate()) => {}
        () = received(SignalKind::hangup()) => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
