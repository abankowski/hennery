# Session usage and cache retention

The session composer links its last reported context observation to Usage in
the details panel (a separate tab in the mobile sheet). Usage shows the last
completed turn, recorded session totals, reported model rows and the visible
family. Unknown values are absent, never zero. Input, cache reads and cache
writes are disjoint normalized categories. Output is used as reported, without
adding a separate reasoning counter.

## Observations and collection

The host captures optional end-of-turn ACP usage in `turn_ended.usage`. The
standard usage field is enabled explicitly in the pinned Rust ACP schema.
Bundled Claude/Codex profiles additionally interpret their pinned
`_meta.quota.model_usage` shape. Custom runtimes get standard counters only.
An adapter that reports each model call as a `token_usage` update over ACP
v2 (codex-acp 2.18.0, claude-agent-acp 0.120.1) leaves `usage` out of the
turn's idle; a bundled profile then reads the turn's count from
`_meta.quota.token_count`, which the adapter builds from the same numbers,
so the turn counts as it did before. The source is known by the response's
shape, not by the adapter's version. `token_usage` updates themselves are
kept as events but make no transcript item and are not summed: Codex's
count is the root thread's total over the turn, not the sum of its calls,
and a subagent's calls are reported on the subagent's session. A running
total (`cumulativeUsage` on `usage_update`) is never added. No `usage` and
no count is unknown, not zero; a `usage` that is there but invalid is
unknown as before, whatever the quota says, and a steered turn whose
segments do not all count is unknown as a whole, not its last segment.
Counters must be nonnegative integers representable exactly by JavaScript,
with bounded model names and at most 32 model rows.

### Subagent calls

A native subagent's `token_usage` (a `sessionId` other than the root's,
`sessions.agent_session_id`) is a call of this session's turn, named apart
from the turn's count: `TurnUsage.subagents` (`calls`, `tokens`, `counted`)
and `UsageTotals.subagents` (`calls`, `turns`, `tokens`, and the calls by
`apart`, `within`, `unknown` and `pending`). The collector stages a child's
call for the turn the host stamped on it (`indexed.turn_id`), or as pending
between turns, in the `usage_totals` row itself, so a restart loses nothing
and a duplicate frame adds nothing; a replayed call (`early`) is history.
Both adapters count the cache inside `inputTokens`, so the call's input is
`inputTokens` less the two cache counts; a call that does not fit is dropped,
never zero. `UsageTotals.reports_calls` is set by the first `token_usage`
of the session, root or child: without it a missing `subagents` is unknown,
with it none.

At `turn_ended` the turn takes its staged calls and, when it is the turn that
ends now, the pending ones (as carried), and `counted` is read from the
idle's shape with `E` = the model rows' total less the count: no rows or no
count → `unknown`; `E ≥` the calls → `within` (Claude's rows are the
increment of `result.modelUsage`, which counts its subagents); `0 < E <` the
calls → `unknown` (a background subagent's calls straddle a result); `E = 0`
→ `apart` when every call arrived during the turn (Codex: one row equal to
`token_count`, the root thread only), `unknown` when any was carried. A
turn without a count keeps its calls in the session as `unknown`. `apart`
never enters `tokens`, `models` or `reported_turns`, of the session or the
family; the family sums its members' `subagents` with the token totals'
boundaries, and a Hennery child session is a member, not a subagent.

### Grok

Grok Build (1.0.116, ACP v1) reports a turn's count in the prompt response's
`result._meta.usage`, read only when the adapter advertised itself (`_meta.
grokShell` in `initialize`); the flat `_meta.inputTokens` is the last model
call alone and is never read. The count is the whole turn: `inputTokens`
holds the cache, so the input is it less `cachedReadTokens` and
`cacheCreationTokens`; `totalTokens` must equal input plus output or the
turn is unknown; reasoning stays inside the output; `modelUsage` gives the
model rows, `costUsdTicks` (1 USD = 10^10) the turn's cost in USD with
`costIsPartial`, and `usageIsIncomplete` marks the count `incomplete`
(`TurnUsage.precision`; `UsageTotals.incomplete` sums such turns). The
source is `grok`.

Grok's background subagents and the turn they wake are `_x.ai/session_
notification` frames. The host projects them, never the notification itself
(no `output`, `runningText`, paths or `tokens_used`), into
`grok_background_tasks` rows with a `kind` (`subagent`, `wake`; rows without
one are terminals as before) and, when a subagent's or the root's
`turn_completed` arrives, its `usage` as a `RunUsage`. A `subagent_spawned`
is a running `subagent` row and a `subagent_update` (ACP v2 shape, so the
conversation shows the entry under `subagent:<id>` as it does a native
subagent); `subagent_finished` ends the row with `succeeded`, `failed`,
`cancelled` or `unknown`, and with `will_wake` opens a `wake` row that the
subagent's own wake turn closes with the turn's count. Grok runs one wake
turn per subagent and names it `subagent-completed-<subagent_id>`; the
queue's `runningPromptId` (the only field of `queue/changed` read)
announces it. A root `turn_completed` with such a name pays that
subagent's wake alone, once per `prompt_id`; any other during an open
prompt, or named by the answer's `_meta.promptId`, is the prompt's own,
whose answer carries the count; one of neither kind counts nothing and
marks the total partial. A prompt sent during a wake turn waits in Grok's
queue, and its answer does not hold the wake, so the wake's count enters
beside the prompt's turn. While any row is open the session reads
Background and is not parked; after 15 minutes without a signal the row
ends `unknown` and the entry is reopened by the next progress. Parking with
an open row keeps the entry at its last known state.

The collector counts a Grok subagent's turn by the turn it started in, not
the one it ended in, because Grok's main count holds the subagents that
ended inside the turn and no later correction comes: spawned and ended in
the same open turn that is not `incomplete` → `within` ("included in the
counts above", nothing added); ended between turns → `apart`, added at once
with its cost; ended in a later turn or in an `incomplete` one → `unknown`.
A wake's count is the main session's work: it enters the session's tokens,
models and cost and `UsageTotals.wakes` counts it (never `reported_turns`,
never Subagents); one reported inside an open prompt turn only marks the
total partial, so a turn's own `turn_completed` is never counted twice.
A wake turn whose count did not fit marks the total partial. A turn that
started background subagents is `incomplete` and unpriced in Grok 1.0.116,
with no later correction. Costs are
summed per turn and per run into the session total (`partial` when any turn
lacked one or a subagent's relation is unknown): the sum holds the `apart`
subagents, which the token count above leaves out, so the panel says
"Priced by Grok, not your bill." and, with an `apart` share, "Priced by
Grok, subagents included, not your bill." The rows carry no agent name: the
collector takes them only from a `grok` session, drops replays, and an older
collector reads them as commands as before. No other agent enters these
paths.

The panel shows one line under the number: the turn's `Subagents 5K in 2
calls, not in the counts above` / `…, within the model rows` / `Subagents 5K
in 2 calls`; the session's and family's `Subagents 12.3K in 7 calls over 3
turns` with `, not included above`, `, within the model rows` (Grok:
`, included in the counts above`) or `, 8.1K not included above`, and `, 1.2K
pending` for calls no ended turn has taken. No line for none, and none when
the runtime reports no calls. A turn Grok reported as incomplete says so
under its count; the totals say `1.2M of it from 2 turns Grok reported as
incomplete` and count its continuations (`· 1 continuation after a
subagent`) beside the main-loop turns. Model names are redacted
like other host-owned text. Accumulation saturates at the wire limit and marks
the result partial.

The collector stores each owned turn's first valid observation and updates its
session projection in the same transaction. Session/sequence replay and a late
duplicate turn end cannot add it twice. A late response after a synthetic
detach can fill previously missing usage for the same ended turn without
reopening it or changing its lifecycle. Usage cannot name another session's
turn. Invalid observations and missing/cancelled responses do not become zero.
Old turns have no newly invented counts.

Live `usage_update` observations update context and optional reported cost.
Early history replay does not refresh these observations. Context usage is
the runtime's last observation; window sizes can be estimates. The UI shows
its age and unavailable-host state, without interpreting either as cache
residency or expiry. Cost is the latest cumulative runtime reading, never the
sum of cumulative snapshots. Its coverage across attachments is unconfirmed,
and it is not an invoice or remaining subscription allowance.

Session totals are durable, with known/ended turn counts and collection start.
Reported model rows can have a different accounting scope: Claude includes
native subagents, compaction and helper calls; Codex can attribute a prompt
tally to its current model. These rows are not added to the main-loop total.
The per-session display records up to 32 distinct models.

Family totals aggregate available sessions in the same owner's current hat,
including retained closed sessions. Reassigned, deleted or purged members do
not expose their data through another hat. Missing observations make totals
partial. The query is bounded to 256 members (one additional member detects
truncation); currencies are not mixed. Native subagent model rows are not
counted again as independent Hennery family sessions.

### Turns without a summary

A turn whose idle carries neither `usage` nor `_meta.quota.token_count`
(interrupted, a steered turn whose last idle has no count, a cancellation)
gets the sum of the root session's `token_usage` updates stamped with that
turn, marked `precision: approximate` on the turn and added to
`UsageTotals.approximate` (`turns`, `tokens`) of the session and the family.
The sum is used only when the idle gave no number: an idle with a count
discards it, and an idle whose `usage` is there but invalid leaves the turn
unknown, as before. A root call between turns counts nowhere. An update
that names no `sessionId`, or one before the session announced its agent
session id, is neither the root's nor a child's: skipped, never guessed
(the same rule as the recount's). A turn whose
exact count arrives late replaces its approximate one, never the reverse.
A subagent's calls stay in `subagents`. An approximate count can be low: an
interrupted turn's model call in flight may never report, so the UI keeps
the `~` and the note. `precision` is omitted on the wire when exact;
`incomplete` is the adapter's own mark (Grok), rebuilt the same way.

Rebuilding a session's totals from its turn rows (a late replacement, the
command below) never writes a decrease: a rebuilt sum below the stored one,
for any reason other than the approximate count it replaces, is refused and
the stored totals stand, as they do when the rebuild would miss a model
row the stored totals have (the totals keep the first 32 model rows the
live path saw; a rebuild sums the rows in `usage_at` order, and a late
replacement keeps its row's `usage_at` so that order does not move);
`subagents`, `reports_calls`, `partial` and the staged calls are carried
over, not recomputed.

`hennery collector recount-usage [--data-dir <dir>] [--write] [--session
<id>]` fills the ended turns of Codex and Claude sessions over ACP v2 that
were stored without a count by a collector of 0.18.1 to 0.19.0, from the
`acp_update` events it kept: the idle's `token_count` first, the approximate
sum only without it, with the same mark; child sessions are not created.
The root's idles are the turn's segments, summed as the host sums them; an
idle that follows an idle with no other state between is the same turn end
sent again and replaces it (the same `usage`, quota `token_count` and
`model_usage`; the rest of the idle may differ), and two such idles with
different counts leave the turn unknown with that reason.
The host trusts a Claude idle's `_meta.quota` only for the profile that
runs claude-agent-acp's own CLI, not for a Claude session run through the
user's own CLI, whose counts it stores with source `acp`; the stored data
does not name the profile, so the command (and the live path, for the
source of an approximation) reads it from the session's exact counts
only, never from an approximation, which carries the source read this
way (any exact count with source `acp` and none with `claude` means the
user's CLI: the quota is not trusted and the turn stays without a count,
as it did live, with that reason) and, for a Claude session with no
counted turn at all, trusts the quota as for the agent's own CLI: a
limitation, since such a session's quota may be another account's. A
preview unless `--write`: the database is opened read-only, no migration
runs, no byte of the database or its WAL changes; beside a WAL, SQLite's
`-shm` index may be created or rewritten, as by any reader, and without
one the database is opened as immutable and no file appears. The command
refuses a data directory whose collector answers on its admin socket and a
database at another `user_version`; `--write` also holds the database's
writer lock (`hennery.db.writer.lock`, the collector's own) from before
the first read to the end, so a collector without a socket, or one started
meanwhile, cannot write beside it, and a socket it cannot reach for any
reason but "not there" or "nothing listens" stops it. A second run adds
nothing (it reads only turns with `usage IS NULL`); a
session's subagent calls are filled only when the collector never counted
them live (`reports_calls`), so nothing counts twice. The report names each
session's recovered exact and approximate turns, the turns left without a
count and why (an invalid count, replayed history only, no root id, no model
calls, no events), and the sessions skipped because their stored totals do
not match what their turn rows add up to (a turn lost before; checked before
anything is added, so a recovered count never stands in for it) or whose
rebuild would refuse (a model row the recovered turns would push past the
32-row cap), foreseen by the preview with the recovered counts in the
places the write would give them. Events are
read once in order with constant
memory; progress goes to stderr every 10 000 events (200 400 synthetic
events in about 3 s).

## API and presentation

- `GET /api/sessions/{id}/usage` returns the typed `SessionUsage` projection.
- `PATCH /api/sessions/{id}/cache-retention` accepts exactly
  `{"requested":"inherit"|"5m"|"1h"}`. Both routes use ordinary operator
  authentication and mutation-origin protections.
- The selected visible view refreshes usage at most once every five seconds,
  without a second transcript stream. Child usage therefore updates family
  totals even while the parent is idle. Background tabs suspend refreshes.
  Errors retain the last observation and show a visible stale/error state.
- The Compact action is offered only when the session advertises the command,
  and enabled for an idle attached session with settled configuration and no
  queued prompts. It uses ordinary prompt admission and an idempotency key;
  it preserves the operator's composer draft.

The token share is cached-read tokens divided by all reported input
categories. It is shown only when both cache categories are known. It is a
token share, not a request hit rate. There is no cache expiry countdown,
automatic warming, exact miss-cause diagnosis or claimed dollar savings.

## Usage per account

Plan limits belong to the account an adapter is signed in to, not to a
session (redesign 2026-12 §8, §11.8). The bundled adapters report them over
the unstable ACP `quota/status` request and `quota/status_update`
notification (`{pools: [{poolId, label?, state?, meters: [{meterId, label?,
usedPercent?, window?, resetsAt?, status?}]}]}`), and the account over
`auth/status` and `auth/status_update` (`{state, accounts: [{label, email?,
organization?, active?, _meta?}]}`). A host that handles them announces the
`unstable_quota` capability.

- After the start and after each turn, the host asks `auth/status` and
  `quota/status`, each only if the adapter advertised it in `initialize`,
  off the actor and bounded (20 s); a push is taken in as it arrives. The
  host keeps the latest account and pools and sends a `quota_status`
  session frame with the whole snapshot when it differs from the last one
  sent. A read that fails keeps the last one. An adapter without the
  methods causes no frame.
- The collector keeps one row per session (`quota_reports`): the latest
  report, when it took it, and the account key, `<agent>:<email>`
  lowercased or `<agent>:<label>` without an email. A `quota_status` is
  not listed in the transcript and does not move the session up the list;
  a malformed one is kept as the idempotency key only. Deleting the session
  deletes its row.
- `GET /api/usage/accounts` returns `UsageAccounts`: one `AccountUsage` per
  account (its newest report's pools, when it was reported, the hats that
  use it and on which hosts), closest to a limit first; a `HatAccount` per
  hat, host and agent from the latest reporting session of each, with no
  account id when the adapter named none; and the ids of the connected
  hosts whose version reports no limits.
- The web reads it every minute while visible: the rail shows one ring per
  account grouped by agent, with the hat letters that use it, dashed with
  no reading, faded when the report is over an hour old, the reset time in
  place of the percentage when a limit is reached; Settings › Usage shows a
  card per account with its meters and reset times and the table of which
  account each hat uses on each host.

Nothing here is verified beyond its shape: the account is what the adapter
said it is, and the percentages are the provider's own readings.

## Requested retention

The operator may save Inherit, five minutes or one hour for a session's main
Claude conversation. It takes effect on the next attach, without editing global
settings or restarting the service. The host appends
`CLAUDE_CODE_PROMPT_CACHE_TTL` only for an explicit override and only for its
bundled Claude profile. Inherit leaves the operator's existing runtime policy
in place. Internal subagent retention is unaffected.

`session_started.indexed.cache_retention` acknowledges the request handed to a
supported runtime, including Inherit. It is not provider readback. Explicit
requests are refused by unsupported profiles, and the operator resume route
checks the host's `cache_retention` capability before changing session state.
The UI distinguishes a saved preference from the last attached request and
explains the higher one-hour cache-write rate. Existing environment/managed
controls can still take precedence.

Codex and custom-runtime retention controls remain unavailable until their
contract is established. Clearing an old override to Inherit is always allowed,
including after a runtime downgrade. Preferences survive restart and are copied
by New like this. Deleting a session scrubs observations and preferences along
with its transcript.

## Verification

Regression coverage exercises duplicate and late reports, missing and invalid
counts, restart/resume, replay timestamps, cumulative costs, family hat
boundaries and deletion. A fake ACP process reports known counts through the
real host transport and outbox. Browser acceptance reads the resulting
collector API and panel at desktop/mobile widths. These fixtures establish
integration behavior; live provider acceptance is recorded separately.

The current bundled contracts are Claude ACP 0.99.0 with Agent SDK 0.3.312,
and Codex ACP 2.3.0 with CLI 0.165.0. The opt-in
`pinned_runtime_usage_observations` test in `delegation_live.rs` runs one real
turn through an isolated collector, host and credential copy. For Claude it
also saves retention and checks the acknowledgement after park/resume; it
does not verify provider cache residency. Requalify these contracts when
updating the adapter pins.
