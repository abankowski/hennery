# External MCP Events

External clients need explicit Events consent (`hennery:events:subscribe`) plus
session metadata read consent and access to the exact session. Existing grants
remain unchanged. Enable Events in External MCP consent and reconnect the client.
The authenticated MCP endpoint is `/mcp/external/hennery`.

The catalog is `hennery.turn.ended`, `hennery.input.required`,
`hennery.input.closed`, and `hennery.session.unavailable`. Subscribe arguments
contain only `session_id`. Payloads are facts with identifiers and a `session_get`
reference; question text, transcripts and instructions are excluded. A turn ending
does not establish session completion. Read current state before acting on input.

ChatGPT clients use `events/subscribe` with `delivery.mode="webhook"`, a public
HTTPS URL, and a client-generated Standard Webhooks `whsec_` secret encoding
24–64 random bytes. The endpoint must echo the signed verification challenge as
JSON `{"challenge":"..."}`. Application deliveries use Standard Webhooks headers
and `X-MCP-Subscription-Id`. Verify signatures, timestamp freshness and stable
`eventId` values at the receiver. An HTTP success means callback acceptance, not
that an agent ran. Unsubscribe uses the full name/arguments/delivery URL tuple.
The lease defaults to 24 hours and cannot outlive its OAuth grant. Refresh before
`refreshBefore`; expired subscriptions create a fresh future-only incarnation.

Claude beta uses `events/stream` over HTTP with protocol version `2026-07-28`,
per-request protocol metadata and matching MCP method headers. Discover with
`server/discover`. Events, active, heartbeat and termination notifications carry
`_meta["io.modelcontextprotocol/subscriptionId"]` equal to the request ID.
Disconnect cancels the subscription. Streams have separate resource limits.
Clients must reconnect after disconnect; `cursor:null` explicitly means no replay.
The Events extension is pinned to the design sketch dated 2026-02-19 as fetched
2026-12-20; it remains experimental and may change independently of MCP core.

Delivery queues survive collector restart. Facts commit with their source events;
verification cannot skip facts committed while its challenge is pending. Webhooks
retry uncertain deliveries with the same event ID, so consumers must deduplicate.
Queues preserve source order per subscription. The collector limits active
webhook subscriptions to 100 per operator and 20 per session, pending deliveries
to 10,000 per operator, and delivery age to seven days. Capacity pressure leaves
an explicit overflow state; retention gaps stop delivery and require state read
and resubscription. No exactly-once behavior is promised.

Callbacks and secrets are sealed with the existing gateway master key and are
never included in event rows or diagnostics. Keep that key with collector backups.
Egress enforces public HTTPS addresses, no redirects and bounded time/body limits.

For beta debugging set `RUST_LOG=info,hennery_events=debug` (combine with your usual
filters as needed) and restart the collector. The normal rotating collector log
records server-generated trace IDs, fixed profile/method categories, protocol
rejections, stream active/event/heartbeat/closed lifecycle and delivery attempt,
elapsed time and status categories. It excludes callbacks, signatures, tokens,
request IDs, arbitrary client names and payload bodies. Successful webhook logs
establish endpoint acceptance only. Debug heartbeat logs can be disabled by using
`hennery_events=info`.

Local protocol tests do not establish real-client wake-up compatibility. The
installed Claude Code version 2.1.325 is below the documented beta requirement
2.1.345. No Claude/ChatGPT account acceptance, Claude Desktop compatibility,
external messaging or deployment is claimed.

Operator diagnostics are available at `/api/external-events` under operator
authentication; results are paginated and contain only subscription IDs, grant and
session IDs, state, expiry, queue counts and fixed failure categories. Protocol
responses include `x-hennery-trace-id` for correlation with collector debug logs.

The pinned extension source is commit
`537c03d0815f422ce2b347651185164d53abbd32` of
[modelcontextprotocol/ext-events](https://github.com/modelcontextprotocol/ext-events/blob/537c03d0815f422ce2b347651185164d53abbd32/docs/design-sketch-proposal.md).
The fetched design sketch SHA-256 is
`4a3f75a1db48d99f7baa38f4a0129ec5876dcf81935f5ab7bf43715016491f59`.
After a retention gap, read current session state, unsubscribe the old tuple and
subscribe again. Retry-After delta seconds are honored up to five minutes;
HTTP-date Retry-After values use the normal bounded backoff.
