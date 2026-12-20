# Session archive across operator UI and MCP

Approved behavior: archive an already closed session, or request archive with
close using `archive: true`. Ordinary close remains resumable. Archiving retains
history but prevents resume. MCP calls execute directly under existing authority;
only the UI asks for confirmation. Never archive before close completes.

1. Backend: accept an optional close body without breaking empty-body clients.
   Keep archive intent durable across deferred host close and reconciliation.
   Expose an authorized archive helper that rejects nonclosed sessions and is
   idempotent for archived sessions. Test failures, retries and races.
2. Agent MCP: add scoped `session_archive` and `archive` on `session_close`,
   retaining durable receipts and direct-child access checks. External MCP:
   expose the equivalent under existing client scope/control consent and limits.
3. UI: retain Close, add Close & Archive for closable sessions and Archive for
   closed sessions. Orange warning styling, confirmation explaining retained
   history and no resume, above separated red Delete. One close request carries
   intent; do not perform a fragile client-side close/archive sequence.
4. Generate schemas/types, run focused regression tests, owner SQL audit,
   typecheck and strict Clippy sequentially. Review authorization, race handling,
   no-confirmation MCP semantics and UI errors. Publish a clean PR with evidence.

All heavy commands are coordinated by the parent, Cargo jobs/test threads <=2.
No live providers, service restart or deployment is required.
