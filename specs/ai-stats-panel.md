# AI stats panel

WarpOss (`FeatureFlag::LocalOnlyNoAccount`, macOS) gets an AI stats toolbar button, placed
next to iMirror. It opens the right panel in a third mode, `AiStats`, alongside
`CodeReview` and `IMirror`. The panel shows usage and API-value spend for the user's local
Claude Code and Codex, computed only from their own log files on this Mac. Nothing leaves
the machine.

## Data sources (observed 2026-12-11)

### Claude Code

- Files: `~/.claude/projects/<project-dir>/<session>.jsonl`, plus `subagents/` folders.
  There are about 830 projects and 10 GB in total.
- Count lines with `type == "assistant"` whose `message.usage` is present.
  - Fields used: `timestamp` (ISO UTC), `cwd`, `sessionId`, `requestId`, `message.model`,
    and `message.usage` (`input_tokens`, `cache_creation_input_tokens` split into
    `cache_creation.ephemeral_5m_input_tokens` / `ephemeral_1h_input_tokens`,
    `cache_read_input_tokens`, `output_tokens`, `server_tool_use.web_search_requests`).
  - **Dedupe** on `requestId` + `message.id`: the same response can appear on several lines.
- Models seen recently: claude-opus-5-5, claude-opus-4-8, claude-sonnet-5-5,
  claude-haiku-5-5, claude-opus-5, plus aliases like `sonnet`, `opus` and `fable`. Map the
  aliases to the current model of that family.

### Codex

- Files: `~/.codex/sessions/YYYY/MM/DD/*.jsonl`, 6 GB.
- `session_meta` gives the session id and `cwd`; read `cwd` from the payload.
- **Model:** take it from `turn_context` (or the nearest `model` field) before each turn.
- **Usage:** lines with `payload.type == "token_count"`. `info.last_token_usage` holds the
  per-turn delta: `input_tokens`, `cached_input_tokens`, `output_tokens`,
  `reasoning_output_tokens`. Use `last_token_usage`, never the cumulative
  `total_token_usage`, to avoid double counting.
- **Limits:** the same lines carry `rate_limits`:
  - `primary` and `secondary`, each with `used_percent`, `window_minutes` and `resets_at`
    (unix seconds);
  - `plan_type` (e.g. `prolite`);
  - `credits`.
  The newest line across all sessions is the current limit state.
- Models seen: gpt-6.2-sol, gpt-6.1-sol, gpt-6.2-astra. Ignore tool and image model names
  that have no token usage.

### Claude plan limits

The 5-hour session and weekly "% left" are not in the logs.

- Do **not** read the Keychain or any OAuth token.
- Look for a local cache file under `~/.claude/` that already holds these numbers (search
  for keys such as `five_hour`, `seven_day`, `utilization`, `resets_at`). If one exists,
  show it with its age.
- If none does, the Claude limits row says "Limits aren't stored locally" and the rest of
  the Claude data still shows.

## Indexing

The logs total 16 GB, so indexing must be incremental and off the main thread.

- **Window:** only files modified within the last 13 weeks; that is the heatmap range.
- **Persisted index:** per-file aggregates stored in the app's data dir, e.g.
  `ai_stats_index.json` or a small SQLite table. The key is (path, inode); store size,
  mtime and the byte offset read so far.
  - A file that grew is read only from its stored offset.
  - A file that shrank or was replaced is re-read in full.
- **What is stored:** per-file usage buckets per (hour, agent, model, project, session),
  never message text.
- **Parsing:** read line by line with a streaming reader. Skip unparsable lines.
  - Pre-filter cheaply: only JSON-parse lines containing `"usage"` (Claude) or
    `"token_count"` / `"turn_context"` / `"session_meta"` (Codex).
- **First run:** while the first index is built, show progress ("Indexing logs… 312 / 2,140
  files") and render partial results as they arrive.
- **Refresh:** watch the two roots, or poll every 30 s while the panel is visible. New
  lines appear within about 30 s.

## Pricing (API value)

"Spending" is an estimate of what the tokens would cost at API list prices. The panel labels
it "API value (est.)", never as a charge.

- **Rates:** per model, in USD per million tokens: input, output, cache read, 5-minute cache
  write and 1-hour cache write.
- **Price file:** prices live in a user-editable JSON file, `~/.warp/ai-prices.json`, with
  `schema` and `updated` fields. It is created on first run with defaults for the models
  above.
- **Default values:** if `/Applications/Vorssaint.app/Contents/Resources/agent-prices.json`
  exists, read it at runtime as a fallback source, using its `claude.models[]` and
  `codex.models[]` entries. Don't copy that file into the repo.
- **Price lookup order:** the user's file, then the Vorssaint fallback, then unknown.
- **Unknown model:** tokens still count; the dollar value is "—" with a tooltip saying to add
  the model to `~/.warp/ai-prices.json`.
- **Codex math:** non-cached input = `input_tokens - cached_input_tokens`.
  `reasoning_output_tokens` are already part of the output.

## Panel layout

The panel is a vertical scroll of cards in the same visual language as the iMirror panel
and the settings cards: 8px radius, `fg_overlay` fills, 1px borders, 12px gaps. The agent
colours are Claude orange (#D97757) and Codex blue/violet (#7C8CF8). The panel width is
whatever the right panel is; cards reflow into one or two columns.

### Header

- Title "AI stats".
- Range picker: **Today**, **7d**, **30d**, **13w**. It drives every card except Limits and
  Now.
- Refresh button.
- "Updated 12 s ago".

### Cards, top to bottom

1. **Limits** (two columns). Below each bar, a sub-line "Resets in 4h 14m".
   - Codex: plan badge (`prolite`), a bar for each window that exists (e.g. "Week · resets
     3d 23h · 40% left"), and a credits note if relevant.
   - Claude: the cached limits if found, otherwise the "not stored locally" note.
2. **Spending**:
   - a large total, `$58.27`, with "API value (est.)";
   - a stacked bar showing the Claude vs Codex split;
   - "104M tokens · 95% from cache";
   - a "Saved by cache" figure: what the cached tokens would have cost at the full input
     price, minus what they did cost.
3. **Now** (live): sessions with a usage line in the last 2 minutes. For each: agent icon,
   project, model, output tokens written, $ and elapsed time. A pulse dot shows while it is
   live. When nothing is running, it shows "No active sessions" and the last session's
   summary.
4. **Trend**:
   - a bar chart, stacked by agent: hourly for Today (12 AM to 11 PM axis) and daily for
     the other ranges;
   - a range total;
   - hovering a bar shows a tooltip with the time and the $ and tokens per agent;
   - the current hour or day is highlighted.
5. **Models**: the top 6 models by $, each with a proportional bar in its agent's colour,
   the $ amount, and the tokens on hover.
6. **Projects**: the top 6 projects by $. The name is the basename of the `cwd`; hovering
   shows the full path. Same bar style as Models.
7. **Activity**:
   - a 13-week heatmap of daily $, with columns as weeks and rows as days of the week, and
     5 intensity levels using the accent colour;
   - stats: current streak (with a 🔥 count), active days, busiest day (date and $), and
     average per active day.
8. **Breakdown** (extra): a token mix bar (input, cache write, cache read, output and
   reasoning); sessions in range; average $ per session; the longest session; the
   output:input ratio.
9. **Sessions** (extra): the 8 most recent sessions, each with agent, project, model, start
   time, duration and $. Clicking one opens a terminal in that project's `cwd` (a new tab,
   as Warp does for "open folder").

### Empty and error states

- No logs found → a friendly note naming the two folders.
- A parse error in one file → skip that file and count it in a "N files skipped" footer.

## Charts

Use WarpUI primitives: Rect/Container fills for bars and heatmap cells, Flex for axes, and
Text for labels. Charts must stay crisp at any panel width. The heatmap cell size is derived
from the width, clamped to 8 to 14 px.

## Tests

Pure-logic unit tests using fixture JSONL snippets in testdata:

- Claude usage extraction and dedupe;
- Codex last-usage extraction, model attribution and rate limits;
- pricing math (cache writes by TTL, Codex cached input, unknown model);
- bucketing by local hour and day;
- streak and active-days logic;
- resuming incremental offsets;
- price-file parsing, including the Vorssaint fallback format;
- range aggregation.
