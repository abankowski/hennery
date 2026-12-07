# Native Claude ACP v2 steering probe — 2026-12-07

Authenticated stdio probes against the official npm adapter 0.115.0, default model
Claude Opus 5.5. No patch from PR #1682 was applied. Product code was not changed.
Raw wire logs remain in `/tmp/hennery-native-steering-probe/` and are not committed.

## Observations

- Initialization does not advertise `_meta.steering.supported`.
- While streaming a response requested to enumerate 1–2000, a second
  `session/prompt` interrupted the response after the first number. The second
  request was sent at 4.518 s, answered with `messageId` at 4.533 s, and its
  requested marker arrived at 5.022–5.121 s. The only idle was at 5.175 s.
  This is actual steering, not merely a follow-up after the original task finished.
- With mode `default`, a Write request for a disposable file held
  `session/request_permission` open. A prompt sent at 2.490 s remained unanswered
  while permission was open. The probe declined the write at 8.588 s. The old
  turn finished at 11.563 s; the new prompt was acknowledged at 11.566 s and its
  marker arrived at 12.119–12.161 s. Final state was idle at 12.172 s. No write
  was approved. This is deferred delivery, not interruption of an input dialog.
- Idle prompts started a new turn and returned their marker; final `session/status`
  reported idle with no background tasks. Sessions were explicitly closed.
- A short idle transition occurred before a deferred prompt's acknowledgement.
  A host must track pending prompt requests independently of adapter foreground
  state. Otherwise it can falsely publish idle or finish a background task group.

## Limitations

The shell-specific attempts were inconclusive: Claude blocked both compound and
standalone long sleeps before execution. They do not prove steering during a
running shell. One isolated login attempt also failed to refresh an expired OAuth
session; subsequent probes used the earlier probe's refreshed configuration.
These are individual live observations, not a race or compatibility test suite.
Cancellation, reconnect/idempotent retry, multiple simultaneous steers, and native
background-task interactions still need targeted tests before product rollout.

## Consequences for Hennery

Native `session/prompt` is a viable replacement transport for Claude v2 steering.
PR #1682 need not remain the only path, but removing the feature gate alone is
insufficient. Add an explicit native-prompt strategy for a verified adapter version;
keep the extension strategy for adapters that advertise it. An outbound prompt is
pending until acknowledgement, not injected at send time. Preserve permission
handling and include pending deliveries when deciding idle and group completion.
The native response gives `messageId`, not the extension's `injected`/`later`/
`startedNewTurn` outcome. Exact outcome parity, particularly atomic
`idleBehavior: promptRequired`, is not established by this probe.

## Reproduction

`streaming.py` is a throwaway streaming-and-idle probe. Install the pinned adapter
in a temporary directory, then run with `ACP_PROBE_ADAPTER` pointing to its
`dist/index.js` and `ACP_PROBE_CREDENTIALS` pointing to disposable authenticated
Claude credentials. The SDK can refresh and rotate these credentials. The probe
creates its own temporary work/config directories and writes timestamped wire
logs there. It performs real model requests. Permission observations above came
from a separate live probe; that harness remains with the raw evidence in /tmp.

## Implementation follow-up

The product now has the exact-version native strategy described above, stable
idempotency keys, pending-delivery lifecycle fences and logical-turn projection
gates. Unit and fake-wire integration tests cover acceptance, rejection, multiple
deliveries, cancellation, intermediate idle, and token/model aggregation across
SDK boundaries. These automated tests do not extend the live observations or
claim live verification during a running shell. The session header already shows
the negotiated ACP version and fallback reason; negotiation is per session.
