# Continuing an external client's turn after a usage limit

Status: implemented. How clients use it: [external session MCP](../../specs/2026-10-29-external-session-mcp.md),
"Continuing after a usage limit".

## Intent

**Auto continue** schedules a follow-up when a usage limit ends the operator's
turn. A turn opened by an external MCP client stopped there. It should go on by
itself too, without turning external input into operator input.

## Decisions (Artur, 2026-12-29)

1. The hat's existing switch is enough, with the client's `session control`
   consent. No new setting, also for hats where the switch is already on.
2. Turning the switch off cancels waiting continuations of external clients.
   The operator's own scheduled messages stay, as before.
3. Delegated work and messages between sessions are out of scope.

## Approach

A continuation is one more `external_operations` row: `session_prompt`, the
client and grant revision of the stopped operation, a fixed text, and the
session's hat as its admitted hat. Its turn has the origin `external_client`.

Rejected: a row with an external origin in the operator's dispatch queue. That
path acts with operator authority, would repeat every grant check, and is not
visible to the client.

- **Mark.** `digest = 'continuation'`; an admitted operation has a hash there.
- **Once per stop.** `request_key_hash = 'continuation:<sha256 of the turn id>'`
  under the existing unique key; the hash because the receipt outlives a deleted
  session. A client's keys are hashed, so none can collide.
- **Time and link.** In `result.continues`, kept through delivery. The stopped
  operation is not written: its `result.continuation` is looked up on read.
- **No migration.** No column, table or trigger was added.
- **Authority.** `ensure_continuation_in` is part of `external_guard_in`, so it
  holds when the turn opens and at the handoff. The worker runs the same check
  on waiting rows every 5 s, so a reason is readable before the reset. That pass
  only reads until there is something to withdraw.
- **Resume.** A continuation resumes a session only while it is not parked by
  hand, decided in the transaction that starts the resume, and only from
  `parked`. A resume the host never had returns the session there. One it may
  have had ends in `starting` until the next handshake: a reported start lets the
  continuation go on, otherwise the session is `failed` and the continuation is
  `resume_failed`. It never resumes a `failed` session: that would need the
  client's capacity checked again, and could send a second resume while the host
  still works on the first.
- **Fairness.** Continuations take at most two of the worker's four places, one
  for each host. A host that did not answer in time is left out for four probe
  timeouts and then comes after the others. They are chosen apart from the
  worker's 32 operations, so they hold up no other session or client.
- **Switch.** Turning it off also removes the turn of a continuation that is not
  with the host yet, in the same transaction.
- **Superseding.** Admission of an operator's or a client's prompt cancels a
  waiting continuation. One already claimed by the worker finds the newer
  message in the guard. A peer's message is not a newer message in this sense.

## Risks

- An older collector does not know the time and sends a waiting continuation at
  once. Turn the switch off before a downgrade.
- A continuation takes room in the client's bounds (32 pending operations, 4096
  receipts, 1 MiB). At a bound none is scheduled; the collector logs it.
