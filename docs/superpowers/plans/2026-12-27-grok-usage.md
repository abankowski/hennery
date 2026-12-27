# Grok usage, cost and background subagents — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Count a Grok turn (tokens, models, cost), name its subagents' share with the right relation, keep the session in Background while a subagent runs or a wake is pending, and count the wake's work.

**Architecture:** The host reads `_meta.usage` when the adapter advertised `grokShell`, and projects Grok's `_x.ai` subagent notifications into `grok_background_tasks` rows (with `kind` and `usage`) and ACP `subagent_update`s; `GrokWork` in `session/grok.rs` watches them with a 15-minute ceiling. The collector stages Grok runs by the turn the subagent started in, decides `within`/`unknown` for source `grok`, adds wakes and summed costs. No migration, no new frame.

**Tech Stack:** Rust (serde, rusqlite, tokio), React/TypeScript (vitest).

**Spec:** `docs/superpowers/specs/2026-12-27-grok-usage-design.md`

## Global Constraints

- No table, column or `user_version` change; no new `SessionBody` variant.
- Gate on `billing_advertised()` (`_meta.grokShell`), never on the agent name; collector paths additionally require `agent == "grok"`.
- Never forward `output`, `tokens_used`, `runningText`, paths or raw `_x.ai` notifications.
- Unknown is never zero: a `RunUsage`/`TurnUsage` that fails `valid()` is dropped.
- Generated files via `cargo run -p hennery-proto --bin gen`; `CARGO_INCREMENTAL=0`, own `CARGO_TARGET_DIR=/tmp/grok-usage-target`; rustfmt/clippy from `/home/abankowski/toolchain-dl/rust-official/bin`.

## Review Focus

1. A Grok `_meta.usage` with `cachedReadTokens > inputTokens` or `totalTokens ≠ inputTokens + outputTokens` → no count (Task 2 test).
2. A `wake` row with usage inside an open turn → `partial = true`, nothing added (Task 4 test).
3. A child `turn_completed` for a subagent spawned in an earlier turn → `unknown`, never `within` (Task 4 test).
4. A `full` command snapshot must not resolve a subagent or wake member (Task 5 test) nor clear the host's watch (Task 3 test).
5. `subagent_progress` for an expired subagent re-opens it and blocks parking again (Task 3 test).

---

### Task 1: Protocol types

**Files:** `crates/hennery-proto/src/usage.rs`, `codegen.rs`; generated TS and schema.

**Produces:**
```rust
pub struct TurnCost { pub amount: f64, pub currency: String, pub partial: bool }   // valid(): finite, 0..=1e12, 3 uppercase ASCII
pub struct RunUsage { pub tokens: TokenUsage, pub models: Vec<ModelUsage>, pub calls: u64,
    pub cost: Option<TurnCost>, pub precision: Precision }                              // valid(): tokens, rows as TurnUsage, calls 1..=MAX
pub enum Precision { Exact (default), Approximate, Incomplete }   // snake_case; shared text with feat/usage-without-summary
pub struct TurnsSubtotal { pub turns: u64, pub tokens: TokenUsage }
// TurnUsage: + precision: Precision (default, skip when exact), + cost: Option<TurnCost> (default, skip none, ts optional); valid() accepts source "grok"; no Eq
// UsageTotals: + approximate: Option<TurnsSubtotal>, + incomplete: Option<TurnsSubtotal> (default, skip none, ts optional), + #[serde(default)] wakes: u64
```
- [ ] Tests in `usage.rs` `mod tests`: `a_grok_turn_is_a_valid_source_with_a_cost`, `a_run_usage_needs_a_call_and_a_bounded_cost`.
- [ ] Implement; `cargo test -p hennery-proto`; `cargo run -p hennery-proto --bin gen`; commit `feat(proto): a turn's cost and incomplete flag, a Grok run's usage, wakes`.

### Task 2: Host reads `_meta.usage`

**Files:** `crates/hennery-host/src/usage.rs`, `session.rs:2028`.

**Produces:** `pub fn from_response(response, profile, grok: bool) -> Option<Box<TurnUsage>>`; `pub(crate) fn grok_tokens(value: &Value) -> Option<TokenUsage>`; `pub(crate) fn grok_run(usage: &Value) -> Option<RunUsage>`; `pub(crate) fn grok_turn(usage: &Value) -> Option<TurnUsage>`.

- [ ] Tests: `a_grok_turn_counts_its_meta_usage_only_when_advertised` (probe numbers 71730/406/72136/60928/0 → input 10 802, model row `grok-4.7-build`, cost 0.054504 USD, `source grok`; `grok=false` → None; Codex/Claude profile with `grok=true` and a `usage` → unchanged), `a_grok_shape_that_does_not_fit_is_unknown` (total ≠ in+out, cache > input, ticks negative → no cost not zero, `usageIsIncomplete` → precision incomplete, `costIsPartial` → partial, flat `_meta.inputTokens` ignored).
- [ ] Implement; `cargo test -p hennery-host --lib usage`; commit `feat(host): count a Grok turn from its _meta.usage`.

### Task 3: Host projects Grok subagents and watches them

**Files:** `crates/hennery-host/src/session/grok.rs`, `acp_activity.rs`, `session.rs` (handler closure ~1555, select arm, `Activity` field).

**Produces:**
```rust
pub(crate) struct GrokWork { .. }   // Default
impl GrokWork { pub fn notification(&mut self, method: &str, params: &Value, now: Instant) -> Vec<Value>;
                pub fn expire(&mut self, now: Instant) -> Vec<Value>; pub fn next_deadline(&self) -> Option<Instant>; pub fn is_empty(&self) -> bool }
pub(crate) const STALE_AFTER: Duration = 15 min;
// Activity: pub grok: GrokWork; blocks_parking() |= !grok.is_empty(); observe() skips grok rows with kind other than terminal
```
- [ ] Tests in grok.rs: `a_subagent_blocks_parking_from_spawn_to_finish_and_leaves_no_output` (rows + subagent_update shapes, `secret` absent, a `full` command snapshot leaves it, finished → status + idle stopReason), `a_wake_holds_parking_until_the_roots_turn_completed_and_carries_its_usage`, `a_child_turn_completed_is_a_usage_row`, `the_ceiling_releases_a_quiet_subagent_and_progress_reopens_it`, `replay_and_queue_changed_project_nothing_live`.
- [ ] Implement; `cargo test -p hennery-host --lib grok`, `cargo test -p hennery-host --test acp_activity`; commit `feat(host): Grok subagents and wakes as background rows with their usage`.

### Task 4: Collector counts Grok runs

**Files:** `crates/hennery-sessions/src/usage.rs`, `tests/subagent_usage.rs` (new `grok_*` tests).

**Produces:** `Staging { turn: Option<StagedTurn{turn_id, sum, mixed: bool}>, pending, started: BTreeMap<String, Option<String>> }`, `StoredTotals.cost_sum: Option<ReportedCost>`, `cost_missing: bool`; `counted(usage, sum, carried, mixed)`; `observe_call_in` handles `grok_background_tasks`.

- [ ] Tests: `a_grok_subagent_in_its_turn_is_within_and_the_turn_total_stands`, `a_grok_subagent_ending_after_the_turn_is_apart_at_once`, `a_grok_subagent_started_earlier_or_an_incomplete_turn_is_unknown`, `a_wake_counts_in_the_session_totals_not_as_subagents`, `a_wake_inside_a_turn_marks_the_session_partial`, `grok_costs_sum_and_a_missing_cost_is_partial`, `grok_rows_never_flip_reports_calls_and_other_agents_ignore_them`, `replayed_grok_rows_count_nothing`.
- [ ] Implement; `cargo test -p hennery-sessions --test subagent_usage --test usage`; commit `feat(collector): count Grok turns, subagent runs and wakes`.

### Task 5: Collector background rows with kinds

**Files:** `crates/hennery-sessions/src/background.rs` (`grok_tasks`).

- [ ] Tests: `grok_subagent_rows_are_subagent_members_a_full_snapshot_leaves_and_a_rerun_reopens`, `grok_wake_rows_are_members_until_completed_or_unknown`.
- [ ] Implement; `cargo test -p hennery-sessions --lib background`; commit `feat(collector): Grok subagent and wake rows as background members`.

### Task 6: Web copy

**Files:** `web/src/components/SessionUsage.tsx`, `.test.tsx`.

- [ ] Vitest: `grok_lines_name_the_relation_the_cost_and_the_wakes` (within → `included in the counts above`, note `Grok reported this count as incomplete.`, `Priced by Grok, not your bill.`, `· 1 continuation after a subagent`).
- [ ] Implement; vitest, tsc, eslint; commit `feat(web): Grok usage copy`.

### Task 7: View finding, docs, changelog

- [ ] `crates/hennery-view/tests/rules.rs`: `a_child_chunk_without_message_id_joins_the_root_text` pins today's behaviour.
- [ ] Spec `docs/specs/2026-11-02-session-usage.md`, `docs/runtime-acceptance.md`, CHANGELOG; fmt, clippy; commit `docs: Grok usage and background subagents`.
