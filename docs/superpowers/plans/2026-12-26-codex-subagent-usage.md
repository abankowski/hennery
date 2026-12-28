# Subagent usage from `token_usage` — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Count what a Codex turn's native subagents spent, from their `token_usage` updates, as a named value beside the turn's count, without counting Claude's twice.

**Architecture:** The collector (`hennery-sessions`) sums child-session `token_usage` events per turn and per session, staged durably in the `sessions.usage_totals` JSON, and decides at `turn_ended` by the idle's shape whether the sum is apart from, within, or of unknown relation to the shown numbers. Types in `hennery-proto`, one line in the web Usage panel. No host change, no migration.

**Tech Stack:** Rust (rusqlite, serde, ts-rs), React/TypeScript (vitest, Playwright).

**Spec:** `docs/superpowers/specs/2026-12-26-codex-subagent-usage-design.md`

## Global Constraints

- No table, column or `user_version` change anywhere (`hennery-kernel`, `hennery-gateway`, `hennery-sessions` migration lists untouched).
- New protocol fields are optional with serde defaults; `TurnUsage` and `UsageTotals` keep their existing fields and meaning.
- `apart` never enters `UsageTotals.tokens`, `models`, `reported_turns` or the family's token totals.
- Unknown is never zero: a call that does not fit `TokenUsage::valid` is dropped.
- UI copy exactly as the spec's Presentation section; no line for "none" or "not reported".
- Generated files via `cargo run -p hennery-proto --bin gen`; never edit `web/src/generated/protocol.ts` or `schema/hennery-protocol.schema.json` by hand.
- Build with `CARGO_INCREMENTAL=0`; rustfmt/clippy from `/home/abankowski/toolchain-dl/rust-official/bin`.

## Review Focus

1. A `token_usage` whose `usage` has `inputTokens < cachedReadTokens + cachedWriteTokens` or `totalTokens ≠ inputTokens + outputTokens` must be dropped, not stored as a negative or zero (Task 2 test `a_malformed_subagent_call_is_dropped_not_zero`).
2. A late duplicate `turn_ended` for an already ended turn must not move the open turn's staging or `pending` into the old turn (Task 2 test `a_late_duplicate_turn_end_moves_no_staging`).
3. A `token_usage` on the root session must flip `reports_calls` only, with no write when it is already true (Task 2 test `a_root_call_sets_reports_calls_once_and_adds_nothing`).
4. Deleting a session scrubs `usage_totals` (existing `UPDATE … usage_totals = NULL`); the staged sums go with it (Task 2 asserts in `session_deletion_scrubs_staging`).
5. The family of a session with no `subagents` of its own but a member with some shows the member's sum (Task 2 test `family_sums_members_subagents_and_keeps_hennery_children_apart`).

---

### Task 1: Protocol types and the call shape

**Files:**
- Modify: `crates/hennery-proto/src/usage.rs`
- Generated: `web/src/generated/protocol.ts`, `schema/hennery-protocol.schema.json`

**Interfaces (produces):**
```rust
pub struct SubagentCalls { pub calls: u64, pub tokens: TokenUsage }
#[serde(rename_all = "snake_case")] pub enum SubagentCounted { Apart, Within, Unknown }
pub struct SubagentUsage { pub calls: u64, pub tokens: TokenUsage, pub counted: SubagentCounted }
pub struct SubagentTotals { pub calls: u64, pub turns: u64, pub tokens: TokenUsage,
    pub apart: Option<SubagentCalls>, pub within: Option<SubagentCalls>,
    pub unknown: Option<SubagentCalls>, pub pending: Option<SubagentCalls> }
// TurnUsage: #[serde(default, skip_serializing_if = "Option::is_none")] pub subagents: Option<SubagentUsage>
// UsageTotals: #[serde(default, skip_serializing_if = "Option::is_none")] pub subagents: Option<SubagentTotals>
//              #[serde(default)] pub reports_calls: bool
/// An ACP v2 `token_usage.usage` as a `TokenUsage`: cache taken out of `inputTokens`.
pub fn subagent_call(usage: &Value) -> Option<TokenUsage>
impl SubagentCalls { pub fn add(&mut self, tokens: &TokenUsage) -> bool /* exact */ }
```
`TurnUsage::valid` also requires `subagents` (when present) to have `calls ≥ 1`, `calls ≤ TokenUsage::MAX`, valid tokens. `ts(optional)` on the new Option fields so TS reads `subagents?: … | null`.

- [ ] Test (in `usage.rs` `mod tests`) `a_token_usage_call_takes_the_cache_out_of_its_input`: codex `{"totalTokens":5000,"inputTokens":4900,"cachedReadTokens":4000,"cachedWriteTokens":0,"outputTokens":100,"thoughtTokens":0}` → `TokenUsage{input 900, output 100, total 5000, cache_read Some(4000), cache_write Some(0)}`; claude `{"totalTokens":1500,"inputTokens":1400,"outputTokens":100,"cachedReadTokens":1000,"cachedWriteTokens":200,"thoughtTokens":10}` → input 200; without cache keys → input 4900, cache None; `totalTokens ≠ input+output` → None; `cachedReadTokens > inputTokens` → None; `totalTokens: 0` → None.
- [ ] Run `cargo test -p hennery-proto usage::` → fails (no fn).
- [ ] Implement; run → passes.
- [ ] `cargo run -p hennery-proto --bin gen`; `git diff --stat web/src/generated schema` shows only the new fields.
- [ ] Commit `feat(proto): name a turn's subagent usage beside its count`.

### Task 2: Collector staging, commit and totals

**Files:**
- Modify: `crates/hennery-sessions/src/usage.rs`, `crates/hennery-sessions/src/store.rs` (AcpUpdate and TurnEnded branches ~4915–5000), `crates/hennery-sessions/src/external_tools.rs:115`
- Test: `crates/hennery-sessions/tests/usage.rs`

**Interfaces:**
```rust
// usage.rs (private to the crate)
#[derive(Default, Serialize, Deserialize)] struct StoredTotals { #[serde(flatten)] totals: UsageTotals, #[serde(default, skip_serializing_if = "Option::is_none")] staging: Option<Staging> }
#[derive(Default, Serialize, Deserialize)] struct Staging { turn: Option<StagedTurn>, pending: Option<SubagentCalls> }
struct StagedTurn { turn_id: String, sum: SubagentCalls }
/// A `token_usage` as the collector reads it: child calls staged, any call sets `reports_calls`.
pub(crate) fn observe_call_in(conn, owner, id, indexed: &Indexed, payload: &Value, ts) -> Result<()>
/// Called for every `turn_ended`; `ended_now` is whether the turn's row moved to `ended` in this fact.
pub(crate) fn record_turn_in(conn, owner, id, turn, usage: Option<&TurnUsage>, ended_now: bool, ts) -> Result<()>
fn counted(usage: &TurnUsage, sum: &SubagentCalls, carried: bool) -> SubagentCounted
pub(crate) fn totals_in(...) -> Result<UsageTotals>   // unwraps StoredTotals
```
Store wiring: `observe_call_in` runs in the `AcpUpdate` branch for every applied fact whose `update.sessionUpdate == "token_usage"` (root and child; before the `root_payload` split). `TurnEnded` branch calls `record_turn_in(.., usage.as_deref().filter(valid), ended == 1, ..)` where `ended` is the row count of the `UPDATE turns SET state='ended'`. Family loop adds `subagents` with a helper `add_subagents(total: &mut Option<SubagentTotals>, part: &SubagentTotals)`.

Commit rules in `record_turn_in` (only when `ended_now`): take `staging.turn` if `turn_id == turn` else fold it into `pending` (unknown source); `S = in_turn + pending`, `carried = pending.calls > 0`; if `usage` is Some and `S.calls > 0`: `counted(usage, S, carried)` → write `TurnUsage{subagents: Some(..)}` into `turns.usage` (existing first-observation `UPDATE … usage IS NULL`); add to totals `subagents` under the bucket; if `usage` None and `S.calls > 0`: bucket `unknown`, turn row untouched; clear staging. `turns += 1` when S.calls > 0.

Tests (each ingests `SessionBody::AcpUpdate{indexed: Indexed{turn_id: Some("turn"),..}, payload: json!({"sessionId":"sub","update":{"sessionUpdate":"token_usage","usage":{..}}})}` between `TurnStarted` and `TurnEnded`; `seed` sets `agent_session_id` to `"agent-id"`):
- [ ] `a_codex_subagent_call_counts_apart_and_leaves_the_turn_count_alone`: turn usage = codex 43093 with one model row equal; child 5000 → `last_turn.usage.tokens.total 43093`, `subagents {calls 1, tokens.total 5000, counted apart}`, `session.tokens.total 43093`, `session.subagents.apart.tokens.total 5000`, `reports_calls true`.
- [ ] `a_claude_subagent_call_is_within_the_rows_and_the_totals_equal_pr_531`: turn 1500, rows [opus 6500]; child 5000 → within; `session.tokens` equal to the same session without the child event.
- [ ] `rows_exceeding_the_count_by_less_than_the_calls_are_unknown`: rows excess 2000, child 5000 → unknown; `apart` None, `unknown.tokens.total 5000`.
- [ ] `a_call_after_the_idle_is_pending_then_unknown_in_the_next_turn`: child with `turn_id: None` after turn 1 ended → `session.subagents.pending {1, 5000}`, `last_turn.usage.subagents None`; next turn (codex shape, E=0) ends → `counted unknown`, pending None.
- [ ] `a_turn_without_a_count_keeps_its_subagents_in_the_session_as_unknown`: `TurnEnded{usage: None, outcome: Cancelled}` → `last_turn.usage None`, `session.subagents.unknown.tokens.total 5000`, `turns 1`.
- [ ] `a_0_119_2_turn_reports_no_calls_and_grok_is_unchanged`: `finish` with usage and no token_usage → `reports_calls false`, `subagents None`; a session created with agent `grok`, v1 `turn_ended` → same, and `serde_json::to_value(session_usage)` has no `subagents` key under `session`.
- [ ] `a_malformed_subagent_call_is_dropped_not_zero`, `a_root_call_sets_reports_calls_once_and_adds_nothing` (`payload.sessionId == "agent-id"`; `usage_totals` text equal before/after the second root call), `a_late_duplicate_turn_end_moves_no_staging` (ingest `TurnEnded` for turn 1 again while turn 2 is open with staging; turn 2 then ends apart with its full sum), `early_replayed_calls_and_duplicate_seqs_add_nothing` (same seq twice; `early: true`), `a_restart_mid_turn_keeps_the_staged_sum` (file store: ingest call, drop, reopen, end turn → apart 5000), `two_threads_ingesting_calls_sum_exactly` (Arc<Store>, 2×50 calls of 100 tokens → 10 000).
- [ ] `family_sums_members_subagents_and_keeps_hennery_children_apart`: parent apart 5000 + child session (session_families) own turn 100 → `family.totals.tokens.total == parent main + 100`, `family.totals.subagents.tokens.total 5000`, `family.totals.subagents.apart.calls 1`.
- [ ] `session_deletion_scrubs_staging`: stage a call, delete the session → `session_usage` None (existing behaviour) and the row's `usage_totals` NULL.
- [ ] Run `cargo test -p hennery-sessions --test usage` → the new ones fail (fields/functions missing).
- [ ] Implement `usage.rs`, wire `store.rs`, update the `session_usage` tool description: append `Subagent calls (ACP v2 token_usage) are named apart from the turn count; reports_calls says whether the runtime reports calls at all.`
- [ ] Run `cargo test -p hennery-sessions --test usage` and `cargo test -p hennery-sessions --lib usage` → pass; `cargo test -p hennery-sessions --test store --test external_control` still pass.
- [ ] Commit `feat(collector): sum a turn's subagent token_usage apart from its count`.

### Task 3: The line in the Usage panel

**Files:**
- Modify: `web/src/components/SessionUsage.tsx`, `web/src/components/SessionUsage.test.tsx`
- Create: `web/e2e/subagent-usage-captures.spec.ts` (mocked `/api/sessions/:id/usage`, `HENNERY_SUBAGENT_USAGE_CAPTURES`, 390/1280 × light/dark, the Usage tab open)

**Interfaces:**
```ts
export function subagentLine(u: SubagentUsage | null | undefined): string | null      // turn
export function subagentTotalsLine(t: SubagentTotals | null | undefined): string | null // session, family
```
Copy from the spec. `tokenCount` for numbers; `calls === 1 ? 'call' : 'calls'`, `turns === 1 ? 'turn' : 'turns'`. Rendered as `<p className="usage-note usage-subagents">` after the turn's `Breakdown` note and after the Totals `<dl>`.

- [ ] Vitest `names subagent usage apart from, within or without relation to the counts` with the three turn variants and the session variants (all apart, all within, mixed 8.1K, all unknown, pending suffix) and `null` for none; `shows no subagent line when the runtime reports no calls` (fixture `reports_calls: false`, no `.usage-subagents`).
- [ ] `npx --yes pnpm@10 exec vitest run src/components/SessionUsage.test.tsx` → fails.
- [ ] Implement; vitest passes; `npx --yes pnpm@10 exec tsc --noEmit -p .` and `npx --yes pnpm@10 exec eslint src/components/SessionUsage.tsx` clean.
- [ ] Capture spec: fixture session `codex-sub` (codex, apart 5000 on last turn, session 12.3K/7 calls/3 turns apart + 1.2K pending) and `claude-sub` (within); open `/sessions/codex-sub`, click `.usage-meter-button`, wait for `.usage-subagents`, screenshot to `${captures}/usage-${agent}-${width}-${theme}.png`. Run with the build recipe from the toolchain memory; copy PNGs to the `-shots` branch under `docs/shots/subagent-usage/`.
- [ ] Commit `feat(web): one line for a turn's subagent usage`.

### Task 4: Specs, MCP table, CHANGELOG

- [ ] `docs/specs/2026-11-02-session-usage.md`: a "Subagent calls" paragraph after the `token_usage` sentence (shape rule table, staging, buckets, `reports_calls`, UI line).
- [ ] `docs/specs/2026-10-29-external-session-mcp.md:437`: append `Subagent calls of ACP v2 adapters are named apart (`subagents`, `reports_calls`).`
- [ ] `CHANGELOG.md` Unreleased, top: one entry in the house style.
- [ ] `git merge-tree $(git merge-base HEAD b184fbe8) HEAD b184fbe8` clean; `cargo fmt --check`, clippy on the two crates; commit `docs: subagent usage apart from the turn count`.
