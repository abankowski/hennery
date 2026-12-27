# Subagent text apart from the root Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A subagent's ACP updates make their own labelled items in the root's transcript and never merge with, overwrite or stand in for the root's.

**Architecture:** The collector marks a child's `acp_update` with `_view_child` from the set of the session's root ids (`acp_view::Roots`); the fold keys runs, tools and plans by lineage and stamps `Item.subagent`; the web labels such items. The host drops a child's title and command extracts.

**Tech Stack:** Rust (hennery-view, hennery-sessions, hennery-host), ts-rs/schemars codegen (`gen-view`), React + vitest, Playwright captures.

**Spec:** `docs/superpowers/specs/2026-12-27-grok-child-text-design.md`

## Global Constraints

- No migration, no change to the kernel, gateway or `user_version` lists.
- `FOLD_VERSION = 12` (11 belongs to `fix/acp-notice`).
- Nothing of the root's may ever be hidden or relabelled: no roots known ⇒ root.
- Heavy builds only under `flock /tmp/hennery-heavy.lock` with `CARGO_BUILD_JOBS=8`, `CARGO_INCREMENTAL=0`.
- Never run Grok. Push to the fork only; no PR before the dispatcher's review.

## Review Focus

- A session whose `agent_session_id` changed on resume: the old root's chunks fold as root (Task 2 test `a_former_root_is_still_the_root`).
- A session_started never stored (fixture, old host): every event is root (Task 2 test `without_roots_every_update_is_the_roots`).
- A child's `tool_call` with the root's `toolCallId` in v1 (Task 1 test `a_childs_tool_call_does_not_overwrite_the_roots_in_v1`).
- A `pending_opened` for a child's permission request stays a visible question (Task 1 test `a_childs_question_is_shown_as_today`).
- The index built from stored events and the live stream agree on a child's items (Task 2 test `the_stream_and_the_index_label_a_childs_items_the_same`).

---

### Task 1: The fold knows a child's event

**Files:**
- Modify: `crates/hennery-view/src/item.rs` (Item), `crates/hennery-view/src/fold.rs`, `crates/hennery-view/src/lib.rs` (FOLD_VERSION)
- Test: `crates/hennery-view/tests/rules.rs`
- Generated: `web/src/generated/view.ts`, `schema/hennery-view.schema.json` via `cargo run -p hennery-view --bin gen-view`

**Interfaces:**
- Produces: `Item.subagent: Option<String>` (serde default, skipped when None; ts optional). Fold reads `event.body["_view_child"]` (string) as the child's native session id. `FoldState.child_runs: HashMap<String, String>` (serde default, skipped when empty).

- [ ] Tests in `rules.rs` (child events built with `payload.sessionId = "sub"` and `_view_child = "sub"`):
  - `a_childs_chunk_makes_its_own_message`: root "root ", child "[child] ", root "goes on" ⇒ `["message","message"]`, texts `"root goes on"` and `"[child] "`, `items[1].subagent == Some("sub")`, `items[0].subagent == None`.
  - `two_children_keep_their_own_runs`: children "sub" and "sub2" interleaved ⇒ two child messages, each whole.
  - `a_childs_tool_call_breaks_the_childs_run_only`: root chunk, child chunk, child tool_call, child chunk, root chunk ⇒ root one message, child two messages and a tool call.
  - `a_childs_tool_call_does_not_overwrite_the_roots_in_v1`: same `toolCallId` ⇒ two tool items, the child's `subagent` set.
  - `a_childs_plan_does_not_replace_the_roots`: two plan items.
  - `a_childs_question_is_shown_as_today`: child tool_call then `pending_opened` ⇒ question item present, `subagent == None`.
  - `a_chunk_marked_child_without_a_root_is_impossible_but_reads_as_marked`: skip; instead `an_unmarked_child_id_is_the_roots`: payload sessionId "sub" without `_view_child` ⇒ joins the root (nothing disappears when the collector did not mark).
  - Update `a_child_chunk_without_message_id_joins_the_root_text` to assert the marked behaviour (rename `a_marked_childs_chunk_no_longer_joins_the_root_text`).
- [ ] Run `cargo test -p hennery-view --test rules` ⇒ new tests FAIL.
- [ ] Implement: `Item.subagent`; `fn lineage(event) -> Option<&str>`; `fn lineage_prefix(event) -> String` (sha256 hex of `payload.sessionId`, shared with `entity_id`); `Fold.child_runs`; `apply` breaks the event's lineage's run on `acp_update`, all runs otherwise; `user_turn` clears `child_runs`; `chunk` uses the lineage's slot; `entity_id` prefixes a marked v1 event's tool id and any marked plan id with the lineage prefix; `create` stamps `subagent`; `weight` counts it; `FOLD_VERSION = 12`.
- [ ] `cargo test -p hennery-view` all green; `cargo run -p hennery-view --bin gen-view --locked`; commit `feat(view): a subagent's updates make their own labelled items`.

### Task 2: The collector marks a child's event, everywhere it folds

**Files:**
- Modify: `crates/hennery-sessions/src/acp_view.rs` (Roots, `enrich_all`, `project`), `history.rs` (`events_by_id_in`), `store.rs` (both `enrich` loops), `work.rs` (`content_in`, `last_message_at`), `unseen.rs`, `background.rs` (`root_payload` takes `&Connection`)
- Test: in-module tests of `acp_view.rs`, `view.rs`, `work.rs`, `unseen.rs`

**Interfaces:**
- Produces: `pub(crate) struct Roots(HashSet<String>)`, `Roots::load(conn, owner, session) -> Result<Roots>`, `Roots::mark(&self, event: &mut EventDto)`, `pub(crate) fn enrich_all(conn, owner, session, events: &mut [EventDto]) -> Result<()>`.

- [ ] Tests: `a_childs_update_is_marked_and_the_roots_is_not` (v1 session, `session_started` "a", updates with sessionId "a" and "sub"); `a_former_root_is_still_the_root` (two `session_started`, "a" then "b"; "a"'s update unmarked); `without_roots_every_update_is_the_roots`; `the_stream_and_the_index_label_a_childs_items_the_same` (view.rs: ingest a v1 session with child chunks and a child tool call; compare `ItemStream` items with the index's entries: ids, texts and `subagent`); `the_last_message_and_plan_are_the_roots` (work.rs); `a_childs_chunk_does_not_mark_the_session_unseen` (unseen.rs).
- [ ] Run ⇒ FAIL. Implement. `cargo test -p hennery-sessions --lib acp_view view::tests work unseen` green. Commit `feat(collector): mark a subagent's updates for the view, and read the root alone`.

### Task 3: The host drops a child's title and commands

**Files:** `crates/hennery-host/src/session.rs` (`live_update`), tests in the same file.

- [ ] Test `a_childs_title_and_commands_are_not_extracted`: root known as "a"; a `session_info_update` under "sub" yields `indexed.title == None`; under "a" yields `Some`. Implement by comparing `payload["sessionId"]` with the driver's `root_session()`; unknown root ⇒ extract as today. Commit `fix(host): a subagent's title and commands are not the session's`.

### Task 4: The web labels a child's entry

**Files:** `web/src/components/Transcript.tsx`, `web/src/styles/session.css`, test `web/src/components/Transcript.test.tsx` (or the existing items test file).

- [ ] Tests: a child message renders a chip with the subagent item's title; without a subagent item the chip reads "Subagent"; two children titled alike read "Scout 1" / "Scout 2"; `groupToolCallRuns` does not join a child's tool call with the root's.
- [ ] Implement `subagentLabels(items): Map<string, string>` and the chip (`.subagent-tag`, tokens `--st-background-fg/bg`, 12 px, before the row inside `.entry`; `data-subagent`). Commit `feat(web): name the subagent above its entries`.

### Task 5: Changelog, docs, rebuild cost

- [ ] CHANGELOG entry under Unreleased; drop the "Known and left for a later change" sentence of the Grok entry. Add the synthetic rebuild timing test in `history.rs` (a session of 20 000 events, `catch_up` after a stale version, print the time) and record the number in the PR text. Commit.

### Task 6: Captures and the full battery

- [ ] `web/e2e/subagent-text-captures.spec.ts` (opt-in `HENNERY_SUBAGENT_CAPTURES`): a session page fixture with root messages, two subagent entries and their labelled items; 1280 light/dark and 390 light/dark. Shots to branch `fix/grok-child-text-shots` under `docs/shots/grok-child-text/`.
- [ ] Under the lock: `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test -p hennery-view -p hennery-sessions -p hennery-host`, `gen-view --check`, web `typecheck`, `vitest`, the new e2e spec. Report.
