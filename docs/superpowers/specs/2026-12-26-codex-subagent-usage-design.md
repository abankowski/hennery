# Subagent usage from `token_usage` (design)

Accepted by Artur through the dispatcher on 2026-12-26 (design 22:50, rulings ~23:30).

## Intent

codex-acp 2.18.0 over ACP v2 reports the model calls of a native subagent as
`token_usage` updates on the subagent's own session. The turn's idle carries
`_meta.quota.token_count`, which is the root thread's total only
(`PromptTokenUsage` is fed only when `threadId === root`), and one
`model_usage` row equal to it. Hennery reads the idle and nothing else, so a
Codex session with subagents looks cheaper than it is: in the turn, the
session and family totals, the Usage tab and `session_usage` over MCP.

claude-agent-acp 0.120.1 (bot PR #528) sends the same `token_usage` updates
(with `model`), but its idle's `model_usage` rows are the increment of
`result.modelUsage`, which already counts subagents, sidechains and
compaction. Adding the subagents' calls there would count them twice.
0.119.2 sends no `token_usage` at all.

## Goals, non-goals

- Show what the subagents of a turn spent, as a named value beside the
  turn's count, in the turn, the session total, the family total and
  `session_usage`. The existing turn count keeps its meaning exactly.
- Tell "no subagents", "unknown" and a number apart in the data.
- Decide whether the subagents' tokens are outside the shown numbers by the
  shape of the data, never by the adapter's version.
- No new frame, no schema migration, no host change: old hosts and old
  collectors keep working.
- Not now, but room left for: turns without a summary counted from the
  root's `token_usage`; an operator command replaying stored `acp_update`
  events of old Codex turns through the same code (Artur has approved that
  as a separate PR).
- Not: a live counter during the turn, per-call lists, `thoughtTokens`.

## Where the facts already are

The host stamps every `acp_update` with `indexed.turn_id` (the turn open on
the actor when the update arrived) and `indexed.early` (replayed or sent
during the start); it drops `token_usage` as history during `session/load`
(`HISTORY_KINDS`). The collector knows the root session id
(`sessions.agent_session_id`, used by `background::root_payload`) and
`ingest_fact` is idempotent on (session, seq). A child's `token_usage` is
therefore already stored, with `payload.sessionId` ≠ root; nothing reads it.

## Data model (hennery-proto `usage.rs`)

```
SubagentCalls  { calls: u64, tokens: TokenUsage }
SubagentCounted = "apart" | "within" | "unknown"
SubagentUsage  { calls, tokens, counted: SubagentCounted }        // TurnUsage.subagents (optional)
SubagentTotals { calls, turns, tokens,                              // UsageTotals.subagents (optional)
                 apart: Option<SubagentCalls>, within: Option<SubagentCalls>,
                 unknown: Option<SubagentCalls>, pending: Option<SubagentCalls> }
UsageTotals.reports_calls: bool                                     // default false
```

- `apart`: not in `tokens` nor in `models` (Codex). `within`: already in the
  `models` rows (Claude). `unknown`: the shape does not say; not added to
  `apart`, still shown as a number.
- `SubagentTotals.tokens` and `calls` are everything the subagents reported,
  `pending` included; `turns` counts the turns with any.
- `reports_calls` is set on the first `token_usage` of the session, root or
  child. False means the adapter does not report model calls one by one (ACP
  v1, Grok, Claude 0.119.2): a missing `subagents` is then unknown, with it
  true a missing `subagents` means none ran. Zero never appears as a number:
  neither adapter reports a call without tokens (codex-acp `toAcpUsage`
  requires `totalTokens > 0`).
- Shape of a call: both adapters put the cache inside `inputTokens`
  (claude-agent-acp `acpUsage` adds the two cache counts to it; codex-acp
  `toAcpUsage` requires `totalTokens == inputTokens + outputTokens`). The
  collector requires that equality and takes `input = inputTokens −
  cachedReadTokens − cachedWriteTokens`; a call that does not fit
  `TokenUsage::valid` is dropped, never zero. `model` and `thoughtTokens` are
  not read.

## Attribution

A child call is a `token_usage` whose `payload.sessionId` is present and
differs from `sessions.agent_session_id`; nested subagents' ids differ from
the root too. The collector stages it, durably, in the session row:

- with `indexed.turn_id` = the open turn → the turn's staged sum;
- with no `indexed.turn_id` (after the root's idle, before the next prompt)
  → `pending`, committed to the next turn that ends; with no next turn it
  stays `pending` in the session totals ("after the last turn").

Staging and `reports_calls` live in a `StoredTotals` wrapper around
`UsageTotals` in the existing `sessions.usage_totals` JSON column
(`#[serde(flatten)]`), never in the API. `turns.usage` gains the optional
`subagents`. No table, column or `user_version` changes: serde defaults read
old rows, an old collector ignores the new fields.

Steering keeps the turn id (`CarriedUsage` is untouched). `early` updates are
skipped. A duplicate frame after a reconnect is discarded by `ingest_fact`.
A subagent the adapter does not know (Codex, an unknown thread) or has not
announced (Claude) reports on the root session and is not counted; Claude's
are in the rows anyway.

## When the subagents' tokens are outside the shown numbers

Decided at `turn_ended`, when the turn's `TurnUsage` is known. With
S = the staged sum (in-turn plus carried `pending`) and E = Σ `models[].tokens.total_tokens` − `tokens.total_tokens`:

| Condition | `counted` |
|---|---|
| no `TurnUsage` (cancelled without a count, error, incomplete steered sum) or `models` empty | `unknown` |
| E ≥ S | `within` |
| 0 < E < S | `unknown` |
| E = 0 and carried `pending` > 0 | `unknown` |
| E = 0 and all of S arrived during the turn | `apart` |

On the adapters' messages:

- Codex 2.18.0: `("sub", token_usage 5000)` during the turn, idle
  `token_count 43093`, `model_usage [{gpt-5.2-codex, 43093}]` → E = 0, nothing
  carried → `apart`: the turn is 43 093 + 5 000 apart.
- Claude 0.120.1: `("agent-x", token_usage {model, 5000})`, idle `token_count
  1500`, `model_usage [{opus, 6500}]` → E = 5000 ≥ S → `within`; the session
  total stays 1500, as on #531.
- Claude 0.120.1, a background subagent whose task ends after the result:
  the previous turn's rows already held part of its calls (`result.modelUsage`
  is a running total, `TokenUsageReports.subagentCalls` goes out at the task's
  end, `tasks.js endReported`), so the next turn sees 0 < E < S, or E = 0 with
  carried `pending` → `unknown`, never `within` or `apart`.
- Claude 0.120.1, the first result after a resume: the rows are the
  result's own `usage` (`resumedFirstResultModelUsage`), E = 0; subagent calls
  of that turn are then truly outside the rows → `apart` when all arrived in
  the turn, `unknown` when carried.
- Claude 0.119.2: no `token_usage` → `reports_calls` false, nothing shown.
  Grok, ACP v1: no code path touched.

A turn whose own count is unknown has no `TurnUsage` to carry `subagents`: its
staged sum goes to the session totals as `unknown` (visible there, not on
the turn).

## Sums

`apart` never enters `UsageTotals.tokens`, `models`, `reported_turns` or the
family's totals; it is only in the new line. The family sums its members'
`SubagentTotals` (calls, turns, tokens and the four buckets) with the same
boundaries as the token totals. A Hennery child session is a family member,
not an adapter subagent: its own turns count in the family's `tokens`, its
own subagents in the family's `subagents`, and neither crosses over.

## Writes

One child call costs one `SELECT` and one `UPDATE sessions` in the
transaction `ingest_fact` already opens for the event; the turn's `UPDATE`
at `turn_ended` is the one that exists. A root `token_usage` costs the
`SELECT` and an `UPDATE` only when it flips `reports_calls`. Staging is
durable, so a collector restart in the middle of a turn loses nothing, and
`ingest_fact`'s idempotency doubles nothing.

## Presentation

One 12 px `usage-note` line under the existing number, in English, the same
panel on the phone (Usage tab of the sheet) and the desktop:

- Last turn: `Subagents 5.0K in 2 calls, not in the counts above` (apart) ·
  `Subagents 5.0K in 2 calls, within the model rows` (within) ·
  `Subagents 5.0K in 2 calls` (unknown).
- This session, Family: `Subagents 12.3K in 7 calls over 3 turns` + `, not
  included above` when all of it is apart · `, within the model rows` when
  all of it is within · `, 8.1K not included above` when mixed · nothing more
  when all unknown; `, 1.2K pending` appended for calls no ended turn has
  taken yet (after the last turn, or during the running one: the staged sum
  is shown as pending as soon as it is stored, so a sum in progress is
  visible). The wording changed from "after the last turn" in
  implementation, since the same number covers the running turn.
- No line at all for no subagents and for `reports_calls` false (Artur's
  ruling 1: a "not reported" line would appear in every Grok, v1 and current
  Claude session). The unknown state stays in the data and in
  `session_usage`.
- `session_usage` (external MCP) returns the new fields through `totals`;
  its description and the spec's table say so.

## Approaches considered

- Host-side sum in `turn_ended.usage.subagents`: needs a new frame for calls
  after the idle, leaves old hosts out, and the replay of stored events would
  need a second implementation. Rejected.
- Collector-side per event (chosen): the host already stamps what is needed;
  one code path for live and, later, for replayed events.

## Commits

1. design + plan; 2. proto types + collector + tests (red first, on the
three shapes); 3. web line + vitest + capture spec; 4. specs, MCP tool text,
CHANGELOG.
