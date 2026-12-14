# Native ACP subagents and inter-session messages

Fix unsupported transcript rows for ACP v2 `subagent_update`, `session_message`
and the associated `session_message_chunk`. Keep raw stored events unchanged.
This is a view change; a child's idle state must never change root activity or
invent completion, success or cancellation. No provider session controls added.

1. Fold subagent association patches into a bounded `subagent` item keyed by
   enclosing lineage and native child ID. Omitted metadata stays unchanged;
   null clears it. Concrete child state replaces the entire previous snapshot;
   null means unreported, never idle. Display title, description and child state.
2. Fold inter-session message metadata/content by lineage and message ID into
   `session_message` items. Preserve participants and cross-message references
   across chunks and sparse upserts. Content null clears; an array replaces;
   chunks append. Reuse bounded ToolContent blocks, preserving unknown content.
   Never relabel this content as an ordinary root agent reply.
3. Persist entity seeds for partial pages/restarts using existing ACP view
   projection. Bound text, identifiers, item count and total weight. Malformed
   evidence remains diagnosable. Update generated view schema/TypeScript.
4. UI: compact collapsed subagent cards with title/state, safe Markdown
   description; distinct messages between sessions with safe existing content
   rendering and non-link native identifiers in details. Do not fabricate
   navigable Hennery session URLs or completion labels. Metadata-only messages
   remain identifiable; unavailable content is labelled as unreported.
5. Tests: supplied idle/background-empty association and relationship-only
   message examples; running/idle/null snapshots, patch/null rules, streaming,
   replay, separate lineages, preserved content, caps and partial-page seeding.
   Run focused Rust/web tests, codegen checks, typecheck and strict Clippy.
   Publish separately from the archive PR; no deployment or live inference.

Historical compatibility: complete stored groups can be folded by the new
reader without rewriting raw events. Old partial pages that have no prior
native entity seed may lack metadata from earlier turns; the UI reports that
content or state as unreported. Newly ingested entities use the existing
immutable cross-turn seeds. No full-history scan or read-side backfill is added.
