# Turns without a summary — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Count a turn whose idle gave no number from the root's `token_usage` calls, marked approximate, and let an operator recover the turns stored without a count from the events already in the database.

**Architecture:** The collector (`hennery-sessions`) stages the root's calls per turn beside the children's, in the `usage_totals` JSON, and writes an approximate `TurnUsage` at `turn_ended` when the idle carried no summary; a late exact count replaces it and the totals are rebuilt from the `turns` rows under a no-loss guard. The same per-event rules, applied to stored `acp_update` rows in one streaming pass per session, are the operator command `hennery collector recount-usage`. Types and the pure idle parsing live in `hennery-proto`; one helper and two lines in the web Usage panel.

**Tech Stack:** Rust (rusqlite, serde, ts-rs, clap), React/TypeScript (vitest, Playwright).

**Spec:** `docs/superpowers/specs/2026-12-27-usage-without-summary-design.md`

## Global Constraints

- No table, column or `user_version` change; `hennery-kernel` and `hennery-gateway` migration lists untouched. New fields only in JSON columns with serde defaults.
- `Precision`, `TurnsSubtotal`, their placement and the codegen entries use the exact text agreed with the Grok branch (in Task 1); `incomplete` is added to the types and `empty_totals()` but never filled here.
- An approximate count never stands beside or instead of an idle count; an idle with a summary (`usage` not null or `_meta.quota.token_count` not null) that yields no valid count leaves the turn unknown.
- `recompute_totals_in` never lowers `tokens.total_tokens` or `reported_turns` except by its allowance; `subagents`, `reports_calls`, `wakes`, `partial` (true stays true) and the staging are carried over.
- The preview of the command changes no byte of `hennery.db`, `-wal` or `-shm`, runs no migration and leaves no socket.
- Generated files via `cargo run -p hennery-proto --bin gen`; never edit `web/src/generated/protocol.ts` or `schema/hennery-protocol.schema.json` by hand.
- Build with `CARGO_INCREMENTAL=0 CARGO_TARGET_DIR=/home/abankowski/hennery-worktrees/usage-no-summary/target`; rustfmt/clippy from `/home/abankowski/toolchain-dl/rust-official/bin`; `umask 022` for host tests; `npx --yes pnpm@10` in `web/`.
- Never run the command on a real database; tests build their own in a temp dir.

## Review Focus

1. A root `token_usage` after the root's idle but before `turn_ended` (same turn stamp, as the host stamps until `set_open_turn(None)`): it must be in the approximate sum (Task 2 test `a_detached_turn_is_approximated_from_the_roots_calls` sends one after the idle).
2. A turn whose only root idle has `token_count: null` (Codex before its first call) must be approximate when calls exist, not unknown (Task 2 test `a_null_token_count_is_no_summary`).
3. A `turn_ended` with a valid count arriving for a turn already approximate must replace it exactly once and the totals must equal the sum of the rows (Task 2 test `a_late_exact_count_replaces_the_approximate_one_once`).
4. The command on a session resumed mid-history (two `session_started` with different ids): the old turn's root is the old id (Task 3 test `the_root_of_an_old_turn_is_the_session_started_before_it`).
5. The preview on a database with an uncheckpointed WAL: same bytes after (Task 4 test `preview_changes_no_byte_of_the_database`).

---

### Task 1: Proto types and the shared idle parsing

**Files:**
- Modify: `crates/hennery-proto/src/usage.rs` (after `ModelUsage`; `TurnUsage`; `UsageTotals`)
- Modify: `crates/hennery-proto/src/codegen.rs:282-290`
- Modify: `crates/hennery-host/src/usage.rs` (delegate), `crates/hennery-host/src/acp_driver.rs:25-64` (`CarriedUsage` wraps `TurnSum`)
- Modify: every `TurnUsage { .. }` literal in the workspace gains `precision: Precision::Exact` (or `..`), `empty_totals()` gains `approximate: None, incomplete: None`
- Regenerate: `web/src/generated/protocol.ts`, `schema/hennery-protocol.schema.json`

**Interfaces (produces):**
```rust
pub enum Precision { Exact, Approximate, Incomplete }   // + is_exact()
pub struct TurnsSubtotal { pub turns: u64, pub tokens: TokenUsage }
impl TurnsSubtotal { pub fn add(&mut self, tokens: &TokenUsage) -> bool }
pub struct TurnUsage { …, pub subagents, #[serde(default, skip_serializing_if = "Precision::is_exact")] pub precision: Precision }
pub struct UsageTotals { …, pub reports_calls, approximate: Option<TurnsSubtotal>, incomplete: Option<TurnsSubtotal> }
pub fn standard_count(value: &Value) -> Option<TokenUsage>   // was host `standard`
pub fn quota_count(value: &Value) -> Option<TokenUsage>      // was host `quota`
pub fn turn_from_response(raw: &Value, source: &str, verified: bool) -> Option<TurnUsage>  // host `from_response` core
pub fn idle_has_summary(update: &Value) -> bool   // usage not null, or _meta.quota.token_count not null
#[derive(Default)] pub struct TurnSum { pub incomplete: bool, pub usage: Option<TurnUsage> }
impl TurnSum { pub fn add(&mut self, raw: &Value, source: &str, verified: bool) }  // CarriedUsage::add's sum
```

- [ ] **Step 1: Write the failing proto tests** in `usage.rs` `mod tests`: `precision_is_omitted_when_exact_and_read_when_missing` (a `TurnUsage` serialized has no `precision` key; `{"source":"codex","tokens":…,"models":[]}` deserializes with `Exact`; `"approximate"` round-trips), `idle_has_summary_reads_both_fields` (usage null + token_count null → false; usage object → true; token_count object → true; absent both → false), `a_turn_sum_adds_steered_idles_and_marks_overflow` (two Codex quota idles sum; a malformed one sets `incomplete`).
- [ ] **Step 2: Run** `cargo test -p hennery-proto` — expected: compile failure on the new names.
- [ ] **Step 3: Implement** the types with the agreed text, move `standard`/`quota`/`from_response`'s body into `turn_from_response` (the host keeps `from_response(response, profile)` as a thin wrapper mapping the profile to `(source, verified)`), move `CarriedUsage::add`'s sum into `TurnSum::add` (the host keeps `seen` and `finish`). Add the codegen entries before `crate::usage::TurnUsage`. Fix every literal.
- [ ] **Step 4: Run** `cargo test -p hennery-proto -p hennery-host --lib` and `cargo run -p hennery-proto --bin gen` — expected: all pass, `protocol.ts` gains `Precision` and `TurnsSubtotal`.
- [ ] **Step 5: Commit** `feat(proto): a turn's precision and the subtotals it marks; the idle parsing shared with the collector`.

### Task 2: The live path

**Files:**
- Modify: `crates/hennery-sessions/src/usage.rs` (`StagedTurn`, `observe_call_in` → `observe_update_in`, `record_turn_in`, new `recompute_totals_in`, `shown`, family loop)
- Modify: `crates/hennery-sessions/src/store.rs:1167` (`synthesize_turn_end` calls `record_turn_in`), `:4997` (the new name)
- Test: `crates/hennery-sessions/tests/approximate_usage.rs` (new, helpers copied from `subagent_usage.rs`)

**Interfaces (produces):**
```rust
struct StagedTurn { turn_id, sum: SubagentCalls, #[serde(default)] root: SubagentCalls, #[serde(default)] summary: bool }
pub(crate) fn observe_update_in(conn, owner, id, indexed: &Indexed, payload: &Value) -> Result<()>
pub(crate) fn record_turn_in(conn, owner, id, turn, usage: Option<&TurnUsage>, ended_now: bool, ts) -> Result<()>  // unchanged signature
pub(crate) struct Rebuilt { pub applied: bool, pub reason: Option<&'static str> }
pub(crate) fn recompute_totals_in(conn, owner, id, allowance: Option<&TokenUsage>) -> Result<Rebuilt>
pub(crate) fn approximate_turn(agent: &str, root: &SubagentCalls, children: Option<SubagentUsage>) -> TurnUsage
```

- [ ] **Step 1: Write the failing tests** (Codex shapes from `subagent_usage.rs`; an idle is `call_with`'s shape with `{"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[], "_meta":…}`):
  - `a_detached_turn_is_approximated_from_the_roots_calls`: two root calls (5000, 3000) with the turn stamp, a child call 2000, a root idle with `_meta.quota.token_count: null`, one more root call 1000, then `session_parked{adapter_exited}` → last turn `interrupted`, usage `tokens.total 9000`, `precision approximate`, `models []`, `subagents {calls 1, 2000, apart}`; session `tokens 9000`, `reported_turns 1`, `approximate {turns 1, 9000}`, `partial false`.
  - `an_idle_with_a_count_discards_the_root_sum`: root calls then `TurnEnded` with `codex_turn()` → 43093 exact, no `approximate`.
  - `an_idle_with_an_invalid_summary_stays_unknown`: root calls, a root idle with `usage: {"totalTokens":1,"inputTokens":5,"outputTokens":5}`, `TurnEnded` with `None` → turn usage `None`, no `approximate`, `partial true`.
  - `a_null_token_count_is_no_summary` (Review Focus 2).
  - `a_root_call_between_turns_counts_nowhere`: a root call with no stamp → next turn's approximation excludes it, no `pending` change.
  - `a_late_exact_count_replaces_the_approximate_one_once` (Review Focus 3): detach → approximate 9000; then `TurnEnded` with `codex_turn()` for the same turn → usage 43093 exact, session `tokens 43093`, `approximate None`, `reported_turns 1`; the same frame again changes nothing.
  - `recompute_never_lowers_the_stored_totals`: a session with a stored total raised by hand (`UPDATE sessions SET usage_totals=json_set(…,'$.tokens.total_tokens', 1_000_000)` through the test's own connection via `Store::open` on a temp path) → `recompute_totals_in(None)` returns `applied false`, totals unchanged; with `allowance` covering the gap → applied.
  - `recompute_keeps_subagents_reports_calls_and_partial`.
  - `approximate_turns_count_in_the_family`: two sessions in one hat, one approximate → `family.totals.approximate {turns 1, …}`.
- [ ] **Step 2: Run** `cargo test -p hennery-sessions --test approximate_usage` — expected: failures on the missing behaviour.
- [ ] **Step 3: Implement.** `observe_update_in`: keep today's child path; a root `token_usage` with a stamp adds to `root`; a root `state_update` idle with a stamp sets `summary` when `idle_has_summary`. `record_turn_in`: take `root` and `summary` with the staged turn; when `usage` is `None`, `!summary` and `root.calls > 0` → `approximate_turn` (source from `sessions.agent`: `claude`/`codex` else `acp`; `counted` Apart unless `carried`); replacement path: when the incoming count is valid and the stored row's `precision` is approximate, `UPDATE … WHERE usage IS NULL OR json_extract(usage,'$.precision')='approximate'`, then `recompute_totals_in(Some(&old.tokens))`. `recompute_totals_in`: `SELECT usage FROM turns WHERE … state='ended' AND usage IS NOT NULL ORDER BY usage_at, rowid`, rebuild with `add_tokens`/`add_models`, bucket by `precision`, apply the guard. `synthesize_turn_end` calls `record_turn_in(…, None, true, ts)` after its `UPDATE turns`.
- [ ] **Step 4: Run** `cargo test -p hennery-sessions --test approximate_usage --test subagent_usage --test usage` — expected: PASS, the base tests untouched.
- [ ] **Step 5: Commit** `feat(collector): a turn without a summary counts its root's calls as approximate`.

### Task 3: `recount` in the collector crate

**Files:**
- Create: `crates/hennery-sessions/src/usage_recount.rs` (`pub mod usage_recount` in `lib.rs`)
- Test: `crates/hennery-sessions/tests/usage_recount.rs`

**Interfaces (produces):**
```rust
pub struct RecountOptions { pub write: bool, pub session: Option<String> }
pub enum Progress { Events(u64), Session { id: String, candidates: u64 } }
pub struct SessionReport { pub id: String, pub agent: String, pub candidates: u64, pub exact: u64, pub approximate: u64,
    pub unknown: BTreeMap<&'static str, u64>, pub subagent_calls: u64, pub subagents_counted_live: bool, pub skipped: Option<String> }
pub struct Report { pub sessions_scanned: u64, pub events_read: u64, pub sessions: Vec<SessionReport>, pub written: bool }
impl Report { pub fn exact(&self) -> u64; pub fn approximate(&self) -> u64; pub fn unknown(&self) -> u64; pub fn skipped(&self) -> u64 }
pub fn recount(conn: &mut Connection, options: &RecountOptions, progress: &mut dyn FnMut(Progress)) -> Result<Report>
pub const UNKNOWN_INVALID_SUMMARY: &str = "idle with an invalid count";  // also NO_EVENTS, REPLAYED_ONLY, NO_ROOT
```
Owners: `SELECT DISTINCT owner_id FROM sessions`; the function iterates them.

- [ ] **Step 1: Write the failing tests** (a database built with `Store::open(temp)`, events through `store.ingest`, then `drop(store)` and a plain `rusqlite::Connection` for `recount`; a turn "stored without a count" is `end(…, None, Completed)` after root calls and a quota idle):
  - `a_quota_idle_recovers_an_exact_count_and_calls_an_approximate_one`: turn A with a quota idle (43093) → exact; turn B with calls 5000+3000 and a null quota → approximate 8000; turn C with a valid count already → untouched; preview: `turns.usage` still NULL for A and B, report says exact 1, approximate 1; write: A 43093 exact, B 8000 approximate, session `tokens 43093+8000+C`, `approximate {1, 8000}`, `reported_turns 3`; `session_usage` after `Store::open` again agrees.
  - `a_second_run_adds_nothing`: run write twice → identical `usage_totals` and `turns.usage`, second report candidates 0.
  - `the_root_of_an_old_turn_is_the_session_started_before_it` (Review Focus 4): `session_started("a")`, turn 1 calls on "a", `session_started("b")` (resume), turn 2 calls on "b" and a child "c"; both turns recovered, "c" is the only child.
  - `subagents_are_filled_once_and_never_twice`: session X (`reports_calls` false in the row, events ingested with `observe_update_in` disabled: build it by inserting the `acp_update` events with a plain connection after `drop(store)`, body as `serde_json::to_string(&SessionBody::AcpUpdate{…})`) → write fills the turn's `subagents` and `UsageTotals.subagents`, sets `reports_calls`; session Y ingested through the store (live counted: `reports_calls` true, calls in `unknown`) with a turn `end(None)` → write fills the count only, `subagents` totals unchanged, report `subagents_counted_live true`.
  - `an_invalid_summary_and_early_replays_stay_unknown_with_reasons`.
  - `a_session_whose_totals_exceed_its_turns_is_skipped`: raise the stored total by hand → skipped with reason, `turns.usage` unchanged.
  - `--session` limits the scan; a deleted session and an ACP v1 session are not scanned.
  - `#[ignore] two_hundred_thousand_events_in_bounded_time`: 400 sessions × 25 turns × 20 events, inserted with a plain connection in one transaction; assert the report and print the elapsed time (recorded in the PR).
- [ ] **Step 2: Run** `cargo test -p hennery-sessions --test usage_recount` — expected: compile failure.
- [ ] **Step 3: Implement** `recount`: per owner, `SELECT id, agent, agent_session_id, usage_totals FROM sessions WHERE owner_id=? AND lifecycle<>'deleted' AND acp_protocol=2 [AND id=?]`; per session the candidates `SELECT turn_id FROM turns WHERE … state='ended' AND usage IS NULL` into a `HashMap<String, Acc>`; skip the session when empty; one `SELECT kind, body FROM events WHERE session_id=? AND kind IN ('session_started','acp_update') ORDER BY event_id` cursor, parsing each body once with `serde_json::from_str::<SessionBody>`; `Acc { root: SubagentCalls, children: SubagentCalls, summary: bool, sum: TurnSum, replayed_only: bool, root_id: Option<String> }`; the current root id changes at each `session_started`. Decide per turn as the live path does (Task 2's `approximate_turn`; exact from `sum.usage` when valid and `!sum.incomplete`). Write: `BEGIN IMMEDIATE`, `UPDATE turns SET usage=?, usage_at=COALESCE(usage_at, created_at) WHERE … AND usage IS NULL`, subagents per the `reports_calls` rule using `SubagentTotals::of` and `add_subagents`, `recompute_totals_in(None)`; on `applied false` roll back the session's transaction and mark it skipped.
- [ ] **Step 4: Run** the test file and the ignored benchmark once (`-- --ignored --nocapture`); record the time.
- [ ] **Step 5: Commit** `feat(collector): recount the turns stored without a count from their events`.

### Task 4: The CLI

**Files:**
- Modify: `crates/hennery/src/main.rs:159-163` (`CollectorCommand::RecountUsage(RecountArgs)`), dispatch at `:365`
- Create: `crates/hennery/src/recount.rs` (`run(args) -> Result<ExitCode>`, `open(path, write)`, `refuse_running_collector(dir)`, `check_version(conn)`, `print(report)`)
- Test: in `recount.rs` `mod tests`

**Interfaces:**
```rust
#[derive(Args)] struct RecountArgs { #[arg(long, env="HENNERY_DATA_DIR")] data_dir: Option<PathBuf>, #[arg(long)] write: bool, #[arg(long)] session: Option<String> }
fn refuse_running_collector(dir: &Path) -> Result<()>  // UnixStream::connect(dir/admin.sock): Ok → bail "answers: stop the collector first"; NotFound / ECONNREFUSED → Ok
fn check_version(conn: &Connection) -> Result<()>      // PRAGMA user_version == hennery_sessions::store::Store::schema_version(), else bail "…start the collector of this version once first"
fn open(path: &Path, write: bool) -> Result<Connection> // read-only: OpenFlags::SQLITE_OPEN_READ_ONLY | NO_MUTEX; write: READ_WRITE, busy_timeout 5 s, foreign_keys on
```
Data dir resolution as `collector healthcheck`: `--data-dir` else `data_dir::collector()`'s default (the existing helper `healthcheck` uses).

- [ ] **Step 1: Write the failing tests**: `preview_changes_no_byte_of_the_database` (Review Focus 5: build a store with a candidate turn, keep the `-wal` uncheckpointed by dropping the store without a checkpoint — assert `-wal` exists and is non-empty — hash the three files, run `run(preview)`, hash again, equal; also no `admin.sock` in the dir), `a_running_collector_is_refused` (bind a `UnixListener` at `dir/admin.sock` in the test, `run` errs with "stop the collector first"; a stale socket file with nothing listening is not a refusal), `an_older_database_is_refused` (`PRAGMA user_version = 37` after `drop(store)` → error names the collector), `write_fills_the_turn` (then `Store::open` reads 8000 approximate).
- [ ] **Step 2: Run** `cargo test -p hennery recount` — expected: compile failure.
- [ ] **Step 3: Implement**; `print` writes the per-session lines and the summary to stdout, the progress callback to stderr (`\r`-free, one line per 10 000 events and per session), exit code 0 on success, 1 on refusal (the error printed by `main`'s existing path). Expose `Store::schema_version() -> i64` (`MIGRATIONS.len()`) in `store.rs`.
- [ ] **Step 4: Run** `cargo test -p hennery recount` — PASS.
- [ ] **Step 5: Commit** `feat(cli): hennery collector recount-usage, a preview first and a write on request`.

### Task 5: The web panel

**Files:**
- Modify: `web/src/components/SessionUsage.tsx` (`precisionNote`, `Totals`, Last turn)
- Test: `web/src/components/SessionUsage.test.tsx`; `web/e2e/subagent-usage.spec.ts` gains an approximate fixture and a capture

**Interfaces:**
```ts
export function precisionNote(u: TurnUsage | null | undefined): string | null
// approximate → 'Approximate: summed from the turn's model calls; it ended without a count.'
// incomplete  → 'Grok reported this count as incomplete.'   (the Grok branch's arm; both present so the merge is a no-op)
export function approximateTotalsLine(t: UsageTotals): string | null
// '~300K of the total is summed from model calls of 2 turns that ended without a count' (singular '1 turn'); null when none
```
Totals: the turns note becomes `Main loop · 12 of 14 completed turns · 2 approximate` when `approximate.turns > 0`; the line under it via `approximateTotalsLine`. Last turn: `~` before `tokenCount(total)` in the Breakdown header when `precision === 'approximate'` (add a `<p className="usage-number">` only if none exists; else prefix the existing number).

- [ ] **Step 1: Write the failing vitest cases** `marks an approximate turn and says how much of a total is approximate` with the exact strings above and a case for none → null.
- [ ] **Step 2: Run** `npx --yes pnpm@10 vitest run src/components/SessionUsage.test.tsx` — FAIL.
- [ ] **Step 3: Implement**; keep `subagentLine` untouched.
- [ ] **Step 4: Run** vitest, `tsc --noEmit`, and the e2e spec with `HENNERY_SUBAGENT_CAPTURES=<dir>` for the capture — PASS; keep the PNG for the report.
- [ ] **Step 5: Commit** `feat(web): an approximate turn count, marked in the panel`.

### Task 6: Specs, MCP text, README, CHANGELOG

**Files:**
- Modify: `docs/specs/2026-11-02-session-usage.md` (a "Turns without a summary" section after "Subagent calls"; the command), `docs/specs/2026-10-29-external-session-mcp.md` (`session_usage` fields), `crates/hennery-sessions/src/external_tools.rs:115` (description mentions `precision`/`approximate`), `README.md` Recovery (when, stop the collector, copy the three files, preview, `--write`), `CHANGELOG.md` Unreleased (one entry, the undercount of interrupted turns named)

- [ ] **Step 1: Write** the texts; the spec names the possible undercount of an interrupted turn.
- [ ] **Step 2: Run** `cargo test -p hennery-sessions external` (the tool description is asserted in a test? check `grep -rn "reports_calls" crates/hennery-sessions/tests` and update) — PASS.
- [ ] **Step 3: Commit** `docs: turns without a summary, recount-usage, the session_usage fields`.

### Task 7: Whole-branch verification

- [ ] `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings -A clippy::nonminimal_bool -A clippy::search_is_some -A clippy::duplicated_attributes`
- [ ] `cargo test -p hennery-proto -p hennery-host -p hennery-sessions -p hennery` under `umask 022` (environmental failures listed in the report)
- [ ] `web`: `pnpm lint`, `pnpm test`, the e2e spec
- [ ] `git merge-tree` against `origin/main` clean; push to `fork/feat/usage-without-summary`; tell the Grok session the tip.
