# Turns without a summary, and the turns stored without a count (design)

Accepted by Artur through the dispatcher on 2026-12-27 (design 03:10, decisions
1 to 7 as proposed, six added conditions). Builds on the subagent usage design
(2026-12-26) and on #531.

## Intent

codex-acp 2.18.0 (pinned since v0.18.1) and claude-agent-acp 0.120.1 report
each model call of an ACP v2 session as a `token_usage` update and leave
`usage` out of the turn's idle. #531 reads the turn's count from the idle's
`_meta.quota.token_count`. Two gaps remain:

1. A turn whose idle gave no count: interrupted, detached, cancelled before
   the quota, an idle with neither field. Today it has no count and the
   session total says `≥`.
2. Codex turns since v0.18.1, stored before #531 with `usage IS NULL`,
   whose events are in the database.

## Goals, non-goals

- A turn without a count gets the sum of the root session's `token_usage`
  updates stamped with that turn, marked approximate in the data and in the
  UI. Never beside an idle count and never instead of one. A `usage` that is
  there but invalid stays unknown, as in #531. Subagents stay apart, as in
  the base.
- An operator command reads old turns from stored events: only turns with
  `usage IS NULL`; preview by default and writes only with `--write`; a
  second run adds nothing; the session's totals equal the sum of its turns;
  a plain report of what was recovered, what was not, and why. The quota's
  `token_count` first, the approximate sum only without it, with the same
  mark. No `user_version` migration.
- Not: a live counter during the turn; a count for a turn with no stored
  calls; recounting turns that have a count.

## Facts from the code

- The host stamps every `acp_update` with `indexed.turn_id` (the turn open
  on the actor) and `indexed.early` (replayed by `session/load` or sent during
  the start). The root's idle (`state_update` with `usage` and
  `_meta.quota`) reaches the collector as an `acp_update` with the turn's
  stamp, before `turn_ended`. `events.body` is the serialized `SessionBody`.
- Events are never trimmed; they go only with a deleted session, together
  with its turns. `sessions.agent_session_id` changes at every start and
  resume; each `session_started` event carries its own `agent_session_id`.
- The host's `from_response` answers `None` both for an idle without a count
  and for an idle whose `usage` is invalid. `turn_ended` alone cannot tell
  them apart; the stored idle can.
- A detach ends the open turn in the collector (`synthesize_turn_end`,
  outcome `interrupted`) without `record_turn_in`. The host's real
  `turn_ended` may still arrive later from its outbox and writes the count
  when `usage IS NULL`.
- A collector holds `hennery.db.writer.lock` (`hennery_kernel::coordination`,
  flock) while its database is open; a second collector on a data
  directory also stops at `hennery_kernel::admin::bind`, which connects to
  the admin socket first. The socket is not proof: a collector may run with
  no socket (a path too long for one) or start after a check. The command
  takes the same lock for `--write` through the kernel's narrow public
  `WriterLock::acquire` (an existing database, nothing created, nothing
  migrated) and holds it to the end.
- Codex's `token_usage` has no `model`; Claude's has.

## Data model (hennery-proto `usage.rs`)

Shared with the Grok usage branch, same text on both sides, right after
`ModelUsage`:

```
Precision = exact (default, omitted on the wire) | approximate | incomplete
TurnsSubtotal { turns: u64, tokens: TokenUsage }
TurnUsage.precision: Precision              // after `subagents`
UsageTotals.approximate: Option<TurnsSubtotal>   // after `reports_calls`
UsageTotals.incomplete: Option<TurnsSubtotal>    // filled by the Grok branch
```

`approximate` is summed from the adapter's per-call reports; the turn had no
summary. `incomplete` is the adapter's own summary, which it says covers only
part of the turn (Grok). The subtotals say how much of `UsageTotals.tokens`
carries the mark: the turns are in `tokens` and `reported_turns`, so the
session total is the sum of its turns and `partial` keeps its meaning,
coverage. The family sums both bucket by bucket, like `subagents`.

The pure parsing of an idle moves from `hennery-host/usage.rs` to
`hennery-proto::usage`: `standard_count`, `quota_count`,
`turn_from_response(raw, source, verified)`, `idle_has_summary(update)` and
`TurnSum` (the sum of a steered turn's idles, as `CarriedUsage` did). The
host calls them; its behaviour and tests are unchanged. The collector cannot
depend on the host.

## The live path (collector)

In `observe_call_in`, now `observe_update_in`:

- A root call is a `token_usage` whose `payload.sessionId` equals
  `agent_session_id`, with a turn stamp, not `early`. It is staged in
  `StagedTurn.root` (a `SubagentCalls`, beside the children's `sum`),
  durably in `usage_totals`, in the event's transaction. A root call with no
  open turn belongs to no turn and is not counted (decision 2).
- The root's idle `state_update` with the turn's stamp sets
  `StagedTurn.summary` when its `usage` is not null or its
  `_meta.quota.token_count` is not null.

In `record_turn_in`, with the staged turn taken as today:

- A valid count from the host: as today; the root sum is discarded.
- No count and `summary`: unknown, as in #531 (the idle gave a number, but a
  bad one; a steered turn whose carried sum is incomplete is in this case,
  decision 5).
- No count, no `summary`, a root sum above zero: an approximate `TurnUsage`
  with `tokens` = the root sum, `models` empty (decision 4: Codex names no
  model in `token_usage`), `source` from the session's agent (`claude`,
  `codex`, else `acp`), `precision: approximate`. Its subagents are apart by
  construction (the root sum has no child calls), `unknown` when any were
  carried from `pending`. A shape fact, not a version fact.
- No count, no `summary`, no root sum: unknown, as today.

An approximate count can be low: an interrupted turn's model call in flight
may never report. The UI keeps the `~`.

`synthesize_turn_end` calls `record_turn_in` with no count, so a turn
interrupted by a detach gets its approximation.

A late exact count replaces an approximate one, never the reverse (decision
3): `UPDATE turns … WHERE usage IS NULL OR precision = 'approximate'` when
the incoming count is valid, then `recompute_totals_in`. The turn's
subagents stay named on it; the approximation had them apart by
construction, the exact count has a shape of its own to read them by
(`counted`), so a Claude count whose model rows hold them moves the calls to
`within` in the session's buckets too; calls carried from between turns
stay unknown, which no shape can tell.

### `recompute_totals_in`

Rebuilds `tokens`, `models`, `reported_turns`, `since`, `approximate` and
`incomplete` from the session's `turns.usage` rows with the same
`add_tokens`/`add_models` as the live path. It may never lose anything: the
rebuilt `tokens.total_tokens` and `reported_turns` must reach a floor the
caller states, else the stored totals stay. The live path's floor is the
stored total less the approximate count being replaced plus the exact one,
computed with the replacement substituted for its row before the row is
written: row and aggregate change together or not at all. The command
first checks that the rows as stored add up to the stored aggregate (total,
turns, models) and skips the session otherwise, so a recovered count never
stands in for a turn lost before; after writing, its floor is the stored
total plus what it recovered. Fields the rebuild does not compute are
carried over untouched: `subagents`, `reports_calls`, `wakes`, `partial`
(kept true when stored true), the staging; the cost is its own column.

### Restart, duplicates, replays

The staging is in the database, so a collector restart in a turn loses
nothing. `ingest_fact` is idempotent on (session, seq); a duplicate
`turn_ended` is stopped by the `usage IS NULL` guard; `early` replays are
skipped, also those of hosts from before #531, which stored them without a
turn stamp.

## The command

`hennery collector recount-usage [--data-dir <dir>] [--write] [--session <id>]`,
beside `collector healthcheck`. The data directory is resolved as `admin`
resolves it (`--data-dir`, else the installed collector's or `up`'s, else the
platform default; `up`'s directory stands for its `collector/`). The logic is
`hennery_sessions::usage_recount::recount(conn, options, progress) -> Report`
for the database's owner (`hennery_kernel::db::stored_owner`, the row every
  store binds to, read without migrating); `usage_recount::open_database(path, write)` opens the
database and checks its version; the binary refuses a running collector and
prints.

- **Refusals.** A collector serving the directory: the command connects to
  `admin.sock` as `admin::bind` does and refuses when it answers; it binds
  nothing and removes nothing. A database behind this binary's `user_version`:
  refused in both modes, "start the collector of this version once first".
  The preview opens the database read-only (no migration, no checkpoint, no
  file change, WAL included); `--write` opens it read-write.
- **Scope.** Sessions with `lifecycle <> 'deleted'` and `acp_protocol = 2`,
  any agent (the events' shape decides, decision 6). Turns with
  `state = 'ended' AND usage IS NULL`. Deleted sessions have no turns.
- **One pass per session** over its `session_started` and `acp_update`
  events in `event_id` order, through a cursor; accumulators only for the
  candidate turns, so memory is constant in the number of events. The root
  of a turn is the `agent_session_id` of the last `session_started` before
  the turn's first event, else `sessions.agent_session_id`; with neither the
  turn is reported as "no root id" and skipped. A child is a
  `payload.sessionId` other than the root's.
- **The turn's count.** The quota's `token_count` from the root's idles with
  the turn's stamp, summed as `TurnSum` does for a steered turn, first. Else
  the approximation from the root's calls under the live rules, `summary`
  included, with the same `precision`. Reasons for no count: "idle with an
  invalid count", "no events of this turn", "replayed history only", "no root
  id".
- **Subagents, never twice.** A session whose `reports_calls` is true was
  counted live by a collector with the subagent feature: its calls are in
  `subagents`, the staging or `pending` already, so the command fills the
  turn's count only and reports the subagents as skipped because the
  session already reports calls. With
  `reports_calls` false nothing was counted live: the command fills the
  turn's `subagents` and the session's `subagents` from the same pass and
  sets `reports_calls`. A session that was mixed (old turns before the
  feature, newer ones under it) keeps its live subagent sums and gets none
  for the old turns: never twice, possibly less.
- **Write.** One `IMMEDIATE` transaction per session: `UPDATE turns … WHERE
  usage IS NULL` (idempotent), then `recompute_totals_in`; a session the
  guard refuses is skipped whole, with the reason. A second run finds no
  candidates.
- **Report.** On stdout, one line per session with candidates and a summary:
  candidate turns; recovered exact; recovered approximate; left without a
  count, by reason; subagent calls filled, or skipped because the session
  already reports calls; sessions
  skipped by the totals guard; "written" or "preview, nothing written".
  Progress on stderr every 10 000 events and at each session's end. The
  measured time and event count on a synthetic database are in the plan's
  record.

## Presentation

- Last turn: `~` before the number and a `usage-note` line, `Approximate:
  summed from the turn's model calls; it ended without a count.`
- This session, Family: under the number `12 of 14 completed turns · 2
  approximate`, and a line `~300K of the total is summed from model calls of
  2 turns that ended without a count` (singular `1 turn`). The Grok branch's
  incomplete line sits in the same place through the same
  `precisionNote(usage)` helper beside `subagentLine`.
- Settings › Usage shows account limits, not token totals: unchanged.
- `session_usage` over MCP returns the fields through `totals` and
  `last_turn`; its description and the spec's table say so.

## Operator documentation

README, Recovery: when to run `recount-usage` (Codex or Claude turns from
before 0.20 show "No token counts were reported"), stop the collector first
(the command refuses a collector that answers on its socket, and `--write`
is refused by the writer lock of one that does not), copy `hennery.db`,
`hennery.db-wal` and `hennery.db-shm` first, preview, then `--write`.

## Approaches considered

- Host-side sum (`CarriedUsage`) sent in `turn_ended`: old hosts would stay
  without a count; the replay of stored events would need a second
  implementation. Rejected.
- Collector-side, per event (chosen): the host already stamps what is
  needed; one code path for live events and for the stored ones.
- Totals kept exact-only with the approximation beside: two numbers to read.
  Rejected (decision 1).
- Subtracting a replaced approximate count from the running totals:
  fragile with unknown cache categories. Rebuild from the rows instead, with
  the no-loss guard.
