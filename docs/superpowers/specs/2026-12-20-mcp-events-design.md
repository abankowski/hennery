# MCP Events: wake external conversations from Hennery

Status: implemented and independently reviewed locally. Automated protocol and
state-machine tests pass; live Claude/ChatGPT conversation wake-up remains
unverified. Operator setup and implementation limits: [MCP Events](../../mcp-events.md).

## Intent

Claude and ChatGPT subscribe while talking to Hennery. A completed turn or
request for input then reaches that conversation without repeated session_wait
calls. Receiving clients decide whether and how to run the model. An HTTP
delivery acknowledgment never proves that a model ran or performed an action.

## Existing foundations and constraints

- hennery-sessions stores session events; Hub broadcast is only a wake-up hint.
- delegation_delivery.rs already derives durable notices from facts in their
  transaction. Reuse its pattern, not its agent authority or acknowledgment rules.
- external_mcp exposes scoped OAuth tools through JSON-only Streamable HTTP,
  with older negotiated profiles. It has no events capability today.
- Gateway SSE forwarding is transport plumbing, not an Events subscription owner.
- Standard MCP subscriptions/listen concerns protocol notifications; it alone
  does not deliver application events or wake conversations.

## Approach

Use one durable event projection and subscription service with transport adapters.
Separate vendor queues would duplicate authorization, retries and event semantics.
Using only resources/updated would not satisfy conversation wake-up. Existing
session_wait remains available for clients without Events and explicit recovery.

Build ChatGPT webhook delivery first. Add Claude Code compatibility on the same
event model after inspecting its actual beta wire contract. Do not equate Claude
Channels, standard subscriptions/listen and Events delivery. Claude Desktop chat
is not an acceptance target until its Events support is documented or demonstrated.

## User-visible contract

The user asks an external agent to watch a specific Hennery session. The client
discovers events and creates the subscription, choosing its destination. Hennery
does not guess conversation IDs or use one global destination per OAuth client.
Different conversations can subscribe independently to the same session.

Initial catalog (require exact session_id; no project-wide wildcard):

| Event | Source and meaning |
| --- | --- |
| hennery.turn.ended | Authoritative turn_ended, including outcome and turn_id |
| hennery.input.required | pending_opened; pending_id and input category |
| hennery.input.closed | pending_resolved/cancelled; invalidates prior input request |
| hennery.session.unavailable | Source facts indicating loss/failure; reason |

A turn ending is not necessarily a session completing. Token deltas, generic
progress and transcript messages do not generate external events in v1.

Payload data contains schema_version=1, session_id, source_event_id, relevant
turn_id/pending_id, outcome/reason and an authorized read-tool reference. No
transcript or question text by default. Reads recheck current authority and pending
state. Event data carries facts, never instructions to the recipient model.
The wire envelope follows the selected Events draft: eventId, name, timestamp,
data and cursor. IDs stay stable across retries.

## Discovery and subscription API

Implement events/list, events/subscribe and events/unsubscribe on the existing
authenticated external MCP endpoint. Advertise only supported delivery modes.
Use strict inputSchema and payloadSchema, bounded pagination and explicit errors.

Subscriptions bind authenticated operator, OAuth client and grant, exact session,
event name, canonical filter arguments and client-provided destination. Derive
idempotent identity per draft rules; bind the stored record to its grant without
leaking records across grants. Refresh rechecks authorization. Unsubscribe is
idempotent and owner-scoped. A callback is opaque routing supplied by the client,
not evidence of a trusted conversation identity.

New proposed events:subscribe scope permits subscription management; the existing
session discovery/read scopes must also authorize the selected session and every
payload field. No session control scope is granted by subscribing. Revocation,
session deletion or loss of access stops deliveries and deletes callback secrets.
Check authorization at creation, refresh and immediately before network delivery.

For ChatGPT, retain the current negotiated MCP profile and add capability events.
For Claude beta, implement the complete required 2026-07-28 discovery/request
metadata and transport profile separately; do not merely change a version string.
Unsupported clients continue to receive existing tools without an Events promise.

## Durable storage and race handling

Proposed collector tables:

- external_event_facts: stable ID, owner, session, source fact key, type, version,
  timestamp and bounded payload; unique source fact key plus derived type.
- external_event_subscriptions: identity, grant, filter, destination, protected
  secret reference, generation, expiry, state and activation watermark.
- external_event_deliveries: subscription, event, generation, state, attempts,
  next_attempt_at, lease and last error; unique subscription/event; generation only fences workers, never event identity.
- external_event_projection: durable source scan watermark for recovery/backfill.

Insert projected facts in the same transaction as accepted source facts. Fan-out
may be asynchronous: scan durable rows in order and atomically insert matching
deliveries and advance the watermark. Broadcast only accelerates this scan.
Serialize creation watermark capture with source commits: future-only subscriptions
start after that watermark. Facts arriving during callback verification remain
eligible once verification succeeds. Enqueue matching deliveries even while verifying;
only sending is blocked, so the global scan cannot skip them. Failed verification
never activates delivery. Subscribe waits for bounded verification and returns the
subscription only after success, otherwise a draft-compatible callback error.
Retries recover the same pending identity and watermark. A lost successful response
is recovered idempotently without another activation.

Null cursor means future-only in v1; advertise no replay. Transport retries remain
durable. A new subscription after downtime does not silently replay old activity.
Fresh callback/secret versions invalidate old worker leases. Refresh with unchanged
identity preserves queued delivery and event IDs while the lease is active.
After expiry, reject refresh of the expired ID; creating again establishes a new
subscription incarnation and current watermark, without resurrecting the old queue.
Final generation/authority checks
precede sends; an already in-flight request may complete after cancellation.

## Webhook adapter

Use the draft/OpenAI callback challenge and Standard Webhooks signing through an
established library. Verify before sending application data. Store secrets through
the existing secret protection facility, never in logs, event rows or diagnostics.
Reuse kernel public-only egress controls: HTTPS, address checks at connection time,
no redirects, no private/mixed addresses, bounded body and timeout.

At-least-once delivery, no exactly-once claim. One active worker per subscription;
stable event IDs support recipient deduplication. Retrying an uncertain timeout
may deliver duplicates. Proposed defaults: 10-second request timeout, exponential
backoff with jitter (1s to 5m), bounded Retry-After, retry network/408/429/5xx;
other 4xx suspend delivery with a visible error. Subscription lease defaults to
24h, renewable via refreshBefore; never send beyond expiry or revocation.
Preserve source order within a subscription; a blocked queue must be visible.
Expired undelivered events become recorded failures, never silent success.

Use proposed configurable limits: 100 active subscriptions per operator, 20 per
session, 10,000 pending deliveries per operator, seven-day maximum delivery age.
At saturation reject new subscriptions; existing queues retain a visible overflow
state and rescan watermark rather than dropping facts. Resume after capacity
returns within retention. Retention gaps stop delivery with a diagnostic requiring
resubscription and an explicit state read; do not emit unsupported gap controls.

## Claude adapter and compatibility gate

The documented beta requires Claude Code >=2.1.345, explicit opt-in, a local
interactive terminal and MCP 2026-07-28 HTTP or stdio. Its exact Events delivery
mode must be confirmed from the pinned draft/schema and a real request trace.
This is a blocked adapter detail, not an assumed webhook or stream API.
Pin supported draft revision in code/docs and test fixtures. Keep transport-specific
registration, cancellation and reconnection outside the shared fact projection.
Never advertise a mode before it is implemented and tested.

## Observability and acceptance

Expose owner-visible subscription status, expiry, last delivery, queue lag and
sanitized failure category. Distinguish callback accepted from agent action.
Reuse existing operation/request keys for mutations triggered by agents. Never
automatically execute Hennery controls merely because an event was delivered.

Required tests: commit/subscription race; restart after commit and before enqueue;
duplicate source facts; duplicate subscription and unsubscribe requests; timeout
after receiver acceptance; lease recovery; secret rotation; expired/revoked grants;
cross-owner denial; session deletion; stale input requests; queue saturation and
retention gaps; callback challenge/signature interoperability and SSRF controls.

Real acceptance: two conversations watch the same session independently; a turn
ends without polling; only subscribed conversations receive it; the client starts
the instructed reaction; retry does not cause duplicate Hennery mutation; stopping
one subscription leaves the other active. Repeat for eligible ChatGPT cloud and
Claude Code beta. Desktop Claude support remains unclaimed until separately tested.

## Delivery order and exclusions

1. Durable event projection/subscriptions and isolated callback interoperability.
2. ChatGPT webhook adapter, management diagnostics, real cloud acceptance.
3. Full 2026-07-28 profile and verified Claude Events adapter, real beta acceptance.

No product implementation is authorized by this design alone. Consuming external
MCP Events inside Hennery, project-wide watching and per-token streaming are outside
this scope. Architectural defaults above are proposals for design review.

## Sources verified 2026-12-20

- https://developers.openai.com/plugins/build/mcp-events
- https://code.claude.com/docs/en/mcp#subscribe-to-events-from-an-mcp-server
- https://github.com/modelcontextprotocol/ext-events/blob/main/docs/design-sketch-proposal.md
- https://github.com/modelcontextprotocol/modelcontextprotocol/blob/main/docs/specification/2026-07-28/basic/patterns/subscriptions.mdx
- Local: docs/specs/2026-10-29-external-session-mcp.md;
  crates/hennery-sessions/src/{external_mcp,delegation_delivery,hub,api}.rs.
