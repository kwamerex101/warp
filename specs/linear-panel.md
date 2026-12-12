# Linear panel

WarpOss (`FeatureFlag::LocalOnlyNoAccount`, macOS) gets a Linear toolbar button, placed
after AI stats. It opens the right panel in a fourth mode, `Linear`, alongside `CodeReview`,
`IMirror` and `AiStats`. The panel lists the user's open Linear issues. Clicking a row puts
the issue ID (`BKE-3204 `) at the cursor of the active tab's chat; a small button opens the
issue in the browser. Default builds don't change.

## Sign-in

Signing in works like Claude's Linear connector: one "Connect Linear" button opens the
browser and the user only logs in. There is no OAuth app to create and no client ID to
paste.

### Authorization server

Linear's MCP server publishes its metadata at
`https://mcp.linear.app/.well-known/oauth-authorization-server` (read 2026-12-11):

- `authorization_endpoint` `https://mcp.linear.app/authorize`
- `token_endpoint` `https://mcp.linear.app/token`, which is also the `revocation_endpoint`
- `registration_endpoint` `https://mcp.linear.app/register` (RFC 7591)
- `token_endpoint_auth_methods_supported` includes `none`; PKCE is `S256` only
- grants `authorization_code` and `refresh_token`
- `resource` `https://mcp.linear.app/mcp`; `authorization_response_iss_parameter_supported`

`api.linear.app`'s own OAuth has no registration endpoint, which is why the panel uses this
server.

### Registration

On the first Connect, Warp registers a public client:

```json
{
  "client_name": "WarpOss",
  "redirect_uris": ["http://127.0.0.1:53682/callback", "http://localhost:53682/callback"],
  "grant_types": ["authorization_code", "refresh_token"],
  "response_types": ["code"],
  "token_endpoint_auth_method": "none",
  "scope": "read"
}
```

The returned `client_id` and the redirect URI it was made for are kept in private user
preferences (key `LinearMcpClientRegistration`); a public client ID isn't a secret. The
registration survives sign-out. If the token endpoint answers `invalid_client`, the
registration is dropped and the next Connect registers again.

### Flow

1. Bind `127.0.0.1:53682`. If the port is taken, show that and stop.
2. Register if there is no current registration.
3. Generate a PKCE verifier, its S256 challenge and a random `state`. Open
   `/authorize` with `response_type=code`, `scope=read`, `redirect_uri`, `state`, the
   challenge and `resource=https://mcp.linear.app/mcp` (RFC 8707).
4. The listener accepts connections until it sees `GET /callback`, for 5 minutes, or until
   the user cancels. Other paths get a 404. The page tells the user they can close the tab.
5. Reject a callback whose `state` doesn't match, then one whose `iss` isn't
   `https://mcp.linear.app` (RFC 9207), then an `error` parameter, then a missing `code`.
6. Exchange the code at `/token` with `client_id`, `code_verifier`, `redirect_uri` and
   `resource`.

### Tokens

- One secure-storage item, key `LinearMcpTokens`, under WarpOss's own secure-storage service.
  It holds the access token, refresh token and expiry. Nothing else in the Keychain or on
  disk is read.
- Tokens never reach logs, error messages or `Debug` output.
- An access token that expires within 60 s is refreshed first (`grant_type=refresh_token`,
  `client_id`, `resource`). A 401 from the MCP server triggers one refresh and one retry.
  `invalid_grant` signs the panel out.
- Sign out deletes the item and revokes both tokens at the revocation endpoint (RFC 7009,
  with `client_id`), best effort.
- On startup the panel deletes the items the earlier api.linear.app version left behind
  (`LinearOAuthTokens`, `LinearOAuthClientId`).

## Data

The token is issued for the MCP resource, so data comes from the MCP server
(`https://mcp.linear.app/mcp`, streamable HTTP, `Authorization: Bearer`), not from
`api.linear.app/graphql`.

- The repo's MCP stack (`crates/mcp`, rmcp) is built around configured servers and its own
  auth flow. The panel needs three calls and must tell a 401 apart from other failures, so
  it uses a small JSON-RPC client (`linear/mcp.rs`) instead:
  - `initialize`, keeping `Mcp-Session-Id`, then `notifications/initialized`;
  - `tools/list`, then `tools/call`;
  - each reply may be JSON (one message or a batch) or `text/event-stream`; the reply is the
    message whose `id` matches;
  - the session is closed with `DELETE` afterwards.
- `list_issues` arguments are built from its `inputSchema`: `assignee: "me"` always, plus
  `limit`, `orderBy` (`updatedAt`, or `createdAt` for the Created sorts) and `fields`
  (including `createdAt` and `updatedAt`) when the schema offers them. Changing between an
  Updated and a Created sort refetches. It can't filter
  by state type, so completed and canceled issues are dropped locally. Pages follow the
  returned cursor, up to 6 pages or 250 open issues.
- Tool results are read from `structuredContent`, or else the first text content that is
  JSON. Issues may be a bare array or sit under `issues`/`nodes`; status, team, project and
  labels may be strings or objects; priority may be a number, a name or `{ value }`.
  Unreadable entries are skipped.
- If the server has a `whoami` tool, its result labels the header ("Name · Workspace").
  Otherwise the header shows the workspace slug from an issue URL
  (`https://linear.app/<workspace>/issue/…`).
- The live result has no state colour, so the state dot uses Linear's default colour for
  the `statusType` (triage, backlog, unstarted, started, completed, canceled).
- Refresh when the panel becomes visible, then every 60 s while it's visible, plus a
  refresh button.

## Filtering and sorting

- Filters: status (state name), team, project and label, one value each or "All". Options
  come from the fetched issues.
- Search: case-insensitive substring over identifier and title.
- Sort, from a "Sort" chip next to the filters, kept with the filter state (it survives
  sign-out):
  - Updated (newest), the default;
  - Updated (oldest);
  - Created (newest);
  - Created (oldest);
  - Priority (Urgent 1, High 2, Medium 3, Low 4, then No priority 0).
- Ties fall back to most recently updated, then the identifier. Issues missing the sorted
  date go last in both directions.

## Inserting the ID

The text is the identifier plus a trailing space. It uses the same targeting as the iMirror
screenshot (`terminal/view/image_paste.rs`):

- Warp's input is visible (including a CLI agent's Rich Input) → insert at the cursor.
- Otherwise a CLI agent is running → write it to the PTY as a bracketed paste when the
  program asked for one.
- Otherwise → copy it to the clipboard and say so in a toast.

Nothing is submitted.

## UI

- Signed out: one primary "Connect Linear" button and a line saying it opens Linear in the
  browser, plus the last error if any.
- Signing in: a waiting message with Cancel.
- Signed in: the header shows the user and workspace when known, refresh, sign out and
  close. Below are a search field, four filter chips with inline option lists, and the rows:
  priority glyph, identifier (monospace), title (ellipsized), state dot, priority, state,
  team, project and label chips, due date, and an "open" button that only opens
  `https://linear.app` URLs.
- The chip line ends with "Updated 2h ago · Created 3d ago" in muted text. Times under a week
  are relative; older ones are short dates ("12 Nov", plus the year if it isn't this year).
  Hovering one shows the full local date and time. Below a 340 px chip line, "Created" is
  dropped.
- Loading, empty, error (with retry) and "Showing the first 250" states.

## Tests

- PKCE against the RFC 7636 appendix B vector; the authorize URL including `resource`.
- Registration request and response; OAuth error classification.
- Callback parsing: success, state mismatch, issuer mismatch, `error`, missing code.
- MCP framing: JSON, batch and SSE replies, RPC and tool errors, result extraction.
- `list_issues` parsing for the flat and nested shapes, arguments from the schema, and the
  viewer label.
- Filtering, every sort order (ties and missing dates), relative and absolute date
  formatting against a fixed now, filter options and the inserted text.
- Toolbar placement and saved-config compatibility.
