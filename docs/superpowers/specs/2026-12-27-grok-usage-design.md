# Grok usage, cost and background subagents (design)

Accepted by Artur through the dispatcher on 2026-12-27 (design 00:40, rulings
01:30). Stacked on `fix/subagent-background` (the subagent entry shape) over
`feat/codex-subagent-usage` (`TurnUsage.subagents`).

## Intent

Grok Build 1.0.116 over ACP v1 answers a prompt with no `usage` and sends no
`usage_update`, so a Grok session shows no tokens, no models and no cost. Its
subagents run in the background by default and are not in its
`background_tasks`, so after the turn the session shows Idle and parks while
a subagent still works; when the subagent ends, Grok wakes the main session
and runs a turn nobody prompted.

## Verified facts (live probe, 1.0.116, `agent --no-leader stdio`)

- `result._meta.usage` is the turn: `inputTokens` (cache included),
  `outputTokens`, `totalTokens` = input + output, `cachedReadTokens`,
  `cacheCreationTokens`, `reasoningTokens` (inside output), `modelCalls`,
  `costUsdTicks` (1 USD = 10^10 ticks; absent = unknown, not zero),
  `modelUsage{<model>: the same fields}`, optional `usageIsIncomplete`,
  `costIsPartial`. The flat `_meta.inputTokens` etc. are the last call only.
- `_x.ai/session_notification` carries `turn_completed` (`usage` of the same
  shape, under the completing session's id, `prompt_id`), and, under the
  root's id, `subagent_spawned` (`subagent_id`, `attempt_id`,
  `child_session_id`, `description`, `subagent_type`, `model`),
  `subagent_progress` (every 6–10 s), `subagent_finished` (`status`,
  `will_wake`, `tokens_used` = context size, `output` = the result's text).
  `_x.ai/session/update` is the replayed form.
- A subagent that ends inside the turn is in the turn's `_meta.usage`
  (23 328 + 48 402 = 71 730). One that ends after the turn is not, and the
  wake turn is not either; no later correction comes.
- A wake: `subagent_finished{will_wake:true}`, `_x.ai/queue/changed` (its
  `runningText` holds an internal system reminder: never forwarded), the
  root's chunks, then a second root `turn_completed` with a new `prompt_id`
  and no JSON-RPC response.

## Goals, non-goals

- Tokens, models and cost per Grok turn; the share of its subagents with the
  relation the rulings fix; the wake's work in the session totals, never
  signed as subagents and never counted twice.
- Background status while a subagent runs or a wake is pending; one entry in
  the conversation per subagent; a 15-minute ceiling so a lost signal cannot
  hold the session for good.
- Known by the adapter's advertisement (`_meta.grokShell` in `initialize`,
  the fact the billing read already uses), never by the agent's name or by a
  shape alone. No other agent enters these paths.
- No migration, no new frame, no `user_version`. Old host + new collector and
  new host + old collector both degrade to today's behaviour.
- Not: the child's own transcript (its chunks already reach the root's
  transcript, see Findings), `_x.ai/queue/changed`, `tokens_used`, `output`.

## Host

`usage::from_response(response, profile, grok)`: when `usage` is absent or
null and `grok` (the connection's `billing_advertised`), the count is
`_meta.usage`: input = `inputTokens − cachedReadTokens − cacheCreationTokens`
(checked), output, total (must equal input + output), the two caches;
`modelUsage` rows the same way (≤ 32, names ≤ 128, no control characters);
`source: "grok"`; `precision: incomplete` from `usageIsIncomplete` (the
`Precision` enum shared with the usage-without-summary branch: `exact`,
`approximate`, `incomplete`); `cost` from `costUsdTicks / 1e10` as
`TurnCost{amount, currency: "USD", partial: costIsPartial}`. A shape that does not fit is unknown, never zero.

`session/grok.rs` keeps `GrokWork`: the watched subagents (`subagent:<child>`)
and pending wakes (`wake:<child>`) with the instant of their last signal. Its
`notification` projects:

| Grok | Projection (host → collector, numbers and labels only) |
|---|---|
| `subagent_spawned` | `grok_background_tasks` row `{id: child, kind: "subagent", title: description ≤ 512, status: "running"}` + ACP `subagent_update{sessionId: child, title: subagent_type, description, state{running}}` |
| `subagent_progress` | nothing while watched (the signal is noted); the spawned projection again when the subagent had expired |
| `turn_completed` of a child | row `{id: child, kind: "subagent", status: "running", usage: RunUsage}` |
| `subagent_finished` | row with `status` mapped (`completed` → `completed`, `failed`/`error` → `failed`, `cancelled`/`canceled` → `cancelled`, else `unknown`) + `subagent_update{state{idle, stopReason}}`; with `will_wake` a row `{id: child, kind: "wake", title: "Continuing after: <title>", status: "running"}` |
| `turn_completed` of the root | for each pending wake a row `{id: child, kind: "wake", status: "completed", usage: RunUsage}`; nothing when no wake is pending (the prompt's response carries the count) |
| anything else, `queue/changed` included | nothing |

The replayed form (`_x.ai/session/update`) gives rows with `replay: true`,
no `subagent_update`, no `usage`, no watch. `expire(now)` turns watches
older than 15 min into rows `{status: "unknown"}` (and an idle
`subagent_update` without a stop reason); `Activity::blocks_parking` holds
while any watch is live; the actor wakes at the next expiry. A row's
`kind` other than `terminal` is not a Grok command: `Activity` leaves it to
`GrokWork`, and a `full` command snapshot never clears it.

## Collector

`usage::observe_call_in` reads `grok_background_tasks` of a `grok` session
(never replayed rows):

- a `subagent` row `running` without `usage` notes in which turn the child
  started (`staging.started[child] = indexed.turn_id`, ≤ 64 entries); a row
  with an outcome forgets it;
- a `subagent` row with `usage`: with no open turn → the session's
  `subagents.apart` at once (no turn counted); in turn T, started in T → the
  turn's staged sum; started elsewhere or unknown → the staged sum marked
  `mixed`;
- a `wake` row with `usage`: with no open turn → `tokens`, `models`,
  `wakes += 1`, `since`, cost; inside a turn (a prompt arrived during the
  wake) → nothing added and `partial = true`: whether the prompt's response
  counts the wake is unverified;
- every `RunUsage.cost` and every `TurnUsage.cost` → the session's summed
  cost (`StoredTotals.cost_sum`), `partial` when any priced run lacks a cost
  or says `costIsPartial`;
- `reports_calls` is untouched: Grok reports no calls one by one.

`counted` for `source == "grok"`: `within` when nothing was carried, nothing
mixed and the turn's precision is not `incomplete`; `unknown` otherwise. The
shape rule stays for the other sources. An `incomplete` turn is a reported
turn: its tokens are in the total and in `UsageTotals.incomplete`
(`TurnsSubtotal{turns, tokens}`, shared shape), which the family sums. `totals_in` shows `usage_cost` (a cumulative reading) when there is
one, else the summed cost. The family sums `wakes`.

`background::grok_tasks`: the key is `subagent:<id>` for kind `subagent`,
`wake:<id>` for kind `wake`, `grok:<id>` otherwise; the entry's kind is the
row's; a `full` snapshot resolves only `terminal` members; a `running` row
after an outcome is a fresh run for the two new kinds (the twin's `closed`
rule); `unknown` is accepted as a status. Park keeps the entries "last
known", as for commands.

## Presentation

- Last turn: `Grok reported this count as incomplete.` under the breakdown
  when `precision` is `incomplete`; Totals: `1.2M of it from 2 turns Grok
  reported as incomplete` under the Tokens number.
- Subagents line for Grok: `within` reads `included in the counts above`
  (turn and totals); the other words as the Codex design.
- Tokens note: `· 1 continuation after a subagent` (plural `continuations`)
  when `wakes > 0`.
- Cost note for a `grok` source: `Priced by Grok, not your bill.`

## Status while a wake is pending

Background: the wake is an active member `Continuing after: <title>`, so the
list shows Background and the host does not park, until the root's
`turn_completed` or the ceiling. The host ends turns only on JSON-RPC
responses, so a prompt sent in that window opens its own turn and the wake
cannot close it.

## Compatibility

Old collector + new host: `subagent`/`wake` rows are read as commands under
`grok:<id>` (they still block parking and finish), `usage` and `kind` are
ignored, `source: "grok"` fails `valid()` so the turn stays uncounted as
today, `subagent_update` renders as today's native subagent item. New
collector + old host: no rows with `kind`, no `usage`, no `source: "grok"`:
nothing changes.

## Findings for Artur (not fixed here)

A Grok child's `agent_message_chunk` arrives under the child's session id
without a `messageId`; the view's fold appends it to the root's text. Test
`a_child_chunk_without_message_id_joins_the_root_text` in
`crates/hennery-view/tests/rules.rs` pins today's behaviour.
