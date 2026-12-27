# A subagent's text apart from the root's reply (design)

Approved by Artur on 27 December 2026 (10:16 the task, 10:59 the variant).
Stacked on `feat/grok-usage` (the Grok subagent entry), to be rebased on
`feat/usage-without-summary`.

## The problem

Grok Build 1.0.116 (ACP v1) streams a background subagent's updates on the
root's connection under the child's `sessionId`, without a `messageId`:
`agent_message_chunk`, `agent_thought_chunk`, `tool_call`,
`tool_call_update`, `plan` and others. The fold (`hennery-view`, `chunk()`)
reads a chunk by its update alone, so the child's text joins the root's
reply in one message (test `a_child_chunk_without_message_id_joins_the_root_text`).

What the code does today, for each agent:

- **Codex and Claude (ACP v2).** `acp_view::enrich` prefixes every entity
  id with a hash of the event's `payload.sessionId`, so a child's text and
  tools do not merge with the root's. They become ordinary `message`,
  `thinking` and `tool_call` items in the main conversation, with nothing
  saying they are a subagent's. A v2 chunk without a `messageId` would
  merge as Grok's does.
- **Grok (ACP v1).** The child's text joins the root's run. A v1 tool call
  is keyed `<group>:tool:<toolCallId>`, so a child's call with the root's
  id overwrites the root's. The plan is keyed `<group>:plan` in every
  protocol version, so a child's plan replaces the root's (Codex and Claude
  too).
- **Host.** `state_extracts` (hennery-host `session.rs`) takes a title from
  a `session_info_update` and commands from an `available_commands_update`
  of any session; the collector applies them only when the payload is the
  root's (`background::root_payload`), so the host's extract is the only
  gap, and a defensive one.
- **Readers of text.** The index, pages, the stream and `session_read` fold
  enriched events. `work.rs content_in` (the last message and the plan for
  Work and `session_get`) folds without `enrich`, and `last_message_at`
  counts any text chunk. `unseen.rs` marks a session unseen on a child's
  chunks and tools. Notifications read the title and the turn's end only;
  the session search reads titles, ids and paths; the prompt title is the
  operator's text. None of those three change.

## Decision: the middle variant

The child's items stay separate entries in the main conversation, for all
three agents, each labelled with the subagent it belongs to. Not chosen:
A (Grok alone, unlabelled) and B (the child's content folded under its
subagent entry, out of the main conversation), the latter a separate topic
(paging and the window of a content that spans turns).

Rulings (27 December):

1. A child's plan, title and commands never touch the root's: same PR, all
   agents.
2. A child's activity never marks the session unseen. `last_message` and
   `last_message_at` are the root's only.
3. `session_read` over MCP returns the child's items with their origin
   field; nothing is hidden.
4. `FOLD_VERSION` goes up; the one-off rebuild of every index is accepted.
   Its cost is measured on a synthetic session.
5. Recognising a child: the set of roots is every `agent_session_id` a
   `session_started` of the session reported (start, resume, a change of
   id), plus the session's current one. An event is a child's when it has
   a `payload.sessionId`, the set is not empty and the id is not in it.
   No data means root: nothing ever disappears. The live stream and the
   stored history fold the same, proven by a test.
6. The label is the subagent's title from its entry, else "Subagent";
   visible at 390 px, legible with several subagents, in the design's
   tokens. A child's text without a `messageId` (Grok) has its own run per
   child session and does not cut the root's message into pieces.
7. A child's questions and permission requests work and show as today.

## How

**The collector marks, the fold reads.** `acp_view::Roots` loads the set
once per batch of events and sets `_view_child: <child session id>` on a
child's `acp_update` (never stored; like `_view_entity_prefix`). Every
reader that folds goes through it: the index, the stream, the resume, the
entity projection and `content_in`.

**The fold.** `Item.subagent: Option<String>` is the child's native
session id, set on every item a child's event makes (the origin field of
ruling 3). A run of text belongs to a lineage: the root's run is `run`,
a child's is in `child_runs` by its id (both in `FoldState`); an
`acp_update` breaks only its own lineage's run, any other event breaks
them all, and a `user_turn` clears them. So a child's chunk between two
of the root's leaves the root's message whole, and the child's entry
follows it in the order items first appeared (a merged message keeps its
first chunk's place and time, as today). A child's v1 tool call and any
child's plan are keyed under the lineage's hash, as v2 entities are.

**The host.** `live_update` drops the title and commands extracts of an
update whose `sessionId` is known and is not the root's.

**The collector.** `unseen::record` and `work.rs` (`last_message_at`,
`content_in`) use the same root test.

**The web.** The transcript shows a chip above a child's entry with the
subagent's title (looked up among the loaded `subagent` items by session
id, else "Subagent"; two with one title are told apart by a number), in
the background-state tokens. Tool-call runs group only items of one
lineage.

**Old sessions.** `FOLD_VERSION` 10 → 12 (11 is `fix/acp-notice`'s, agreed
with that session on 27 December). The background scan rebuilds every
index once, newest sessions first, 500 events a batch.

## Not in this change

The child's content under its subagent entry (variant B); a recording of
a Codex or Claude session with a subagent (none exists in the repository;
the v2 facts are read from the code); running Grok (the dispatcher runs
the live probe).
