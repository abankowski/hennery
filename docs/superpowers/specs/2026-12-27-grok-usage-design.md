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

Second live probe (1.0.116, three prompts, three subagents), confirmed:

- The answer's `result._meta.promptId` equals the `prompt_id` of that
  turn's `turn_completed` (3 of 3). Around our prompt, within about 1 ms:
  an empty `queue/changed`, `turn_completed`, `prompt_complete`,
  `sessions/changed`, the JSON-RPC answer.
- `queue/changed` carries `runningPromptId` at the top level of `params`.
  A prompt sent to a free session: `entries:[{id:P}]` without a running
  id, then `entries:[]` with `runningPromptId:P`. `runningKind` is always
  `"prompt"` and tells nothing.
- Each subagent gets its own wake turn, named `subagent-completed-<subagent_id>`:
  `subagent_finished{will_wake:true}`, an empty `queue/changed`, one with
  `runningPromptId:W`, then only `turn_completed` (no `prompt_complete`, no
  answer, no empty queue after).
- A prompt sent during a wake turn waits in the queue and interrupts
  nothing: `queue/changed` entries `[P3]` running `W3`, `turn_completed` of
  W3, running `P3`, `turn_completed` of P3, the answer. P3's `_meta.usage`
  (21 990) does not hold W3 (21 947).
- A turn that started background subagents has `usageIsIncomplete: true`
  and no cost, with no later correction; wake turns and subagents are
  priced.
- Not checked: a subagent ending during another wake turn, `will_wake:
  false`, a subagent's error or cancellation.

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
and the wakes owed (`wake:<child>`, or `wake:subagent-completed-<id>` for a
subagent this host never saw) with the instant of their last signal, the
`subagent_id` → child map, whether the actor's prompt request is
outstanding (`prompt_sent`, `prompt_answered`), and the prompt ids known to
be prompts' own and those of the wake turns already paid (32 each). Its
`notification` projects:

| Grok | Projection (host → collector, numbers and labels only) |
|---|---|
| `subagent_spawned` | `grok_background_tasks` row `{id: child, kind: "subagent", title: description ≤ 512, status: "running"}` + ACP `subagent_update{sessionId: child, title: subagent_type, description, state{running}}` |
| `subagent_progress` | nothing while watched (the signal is noted); the spawned projection again when the subagent had expired |
| `turn_completed` of a child | row `{id: child, kind: "subagent", status: "running", usage: RunUsage}` |
| `turn_completed` of a child the ceiling gave up, or whose spawn was never seen (any session but the root's, which the actor tells `GrokWork`; without it, a session a seen spawn named) | row `{id: child, kind: "subagent", status: "unknown", usage: RunUsage}`: the count is the subagent's, where it would have gone in time (apart between turns, unknown inside a turn); no prompt ends, no wake is paid, no id is learnt, nothing reopens (progress does). A count that does not fit projects nothing |
| `subagent_finished` | row with `status` mapped (`completed` → `completed`, `failed`/`error` → `failed`, `cancelled`/`canceled` → `cancelled`, else `unknown`) + `subagent_update{state{idle, stopReason}}`; with `will_wake` a row `{id: child, kind: "wake", title: "Continuing after: <title>", status: "running"}` |
| `turn_completed` of the root named `subagent-completed-<subagent_id>` (a wake turn) | paid once per `prompt_id`: the wake owed to that subagent alone becomes `{id: child, kind: "wake", status: "succeeded", turn: true, usage: RunUsage}`; other wakes stay owed. With nothing owed to it, the same row under the turn's name. A count that does not fit leaves `turn: true` without `usage` |
| `turn_completed` of the root, any other id, prompt open or id known from the answer's `_meta.promptId` | nothing: the answer carries the count |
| `turn_completed` of the root, any other id, no prompt open and unknown | settles nothing, counts nothing: a row `{id: prompt_id, kind: "wake", status: "succeeded", turn: true}` without `usage`, so the total is partial |
| `queue/changed` | `runningPromptId` alone, nothing else of it: a wake turn's name opens its wake unless owed or paid; any other id during our prompt is the prompt's; otherwise nothing |
| anything else | nothing |

The replayed form (`_x.ai/session/update`) gives rows with `replay: true`,
no `subagent_update`, no `usage`, no watch. `expire(now)` turns watches
older than 15 min into rows `{status: "unknown"}` (and an idle
`subagent_update` without a stop reason); `Activity::blocks_parking` holds
while any watch is live; the actor wakes at the next expiry. A row's
`kind` other than `terminal` is not a Grok command: `Activity` leaves it to
`GrokWork`, and a `full` command snapshot never clears it.

Tracking memory is bounded: one root id, at most 256 subagent ids with
their children, 32 prompt ids of the prompts' own turns, 32 of paid wake
turns, and the live watches.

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
- a `wake` row with `usage` (the host puts it on one row per wake turn):
  `tokens`, `models`, `wakes += 1`, `since`, cost, whether or not a prompt
  turn is open (a prompt sent during a wake waits behind it in Grok's queue
  and its answer does not hold the wake: probe 2); a settled `wake` row
  with `turn: true` and no `usage` → `partial` (the count did not fit, or
  the turn was of no known kind: never a silent loss);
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
- Cost note for a `grok` source: `Priced by Grok, not your bill.`, and when
  the session's subagents have an `apart` share, `Priced by Grok, subagents
  included, not your bill.`: the summed cost holds the subagents the token
  count above leaves out.

## Status while a wake is pending

Background: the wake is an active member `Continuing after: <title>`, so the
list shows Background and the host does not park, until the root's
`turn_completed` or the ceiling. The host ends turns only on JSON-RPC
responses, so a prompt sent in that window opens its own turn and the wake
cannot close it.

Several subagents: each has its own wake and its own wake turn, so the turn
named after one settles that wake alone and the others keep the session
Background until their turns complete. A prompt sent in the window waits in
Grok's queue: its own turn ends with its answer, the wake turn's count
enters beside it. A lost `turn_completed` ends at the 15-minute ceiling.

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
