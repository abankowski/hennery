# Native Claude v2 steering implementation plan

**Goal:** Enable Claude v2 steering without upstream PR #1682, retaining v1 and advertised extensions.
**Architecture:** Select native prompts only for verified Claude adapter 0.115.0 when no extension is advertised. Count pending native deliveries independently of foreground lifecycle; intermediate idle cannot finish a logical turn. Keep raw ACP updates intact; projections hold effective idle until the logical turn ends. Native acceptance can cross a turn boundary, unlike atomic promptRequired on the extension.
**Spec:** spikes/2026-12-07-native-v2-steering/README.md (approved by user to implement).
**Constraints:** one heavy command at a time; Cargo jobs and test threads <=2. Do not restart services. Keep existing ACP badge in session header.

- [x] Add failing driver tests for native handshake selection and idle-before-ack lifecycle.
- [x] Implement native strategy, acknowledgement and pending lifecycle handling; preserve extension behavior.
- [x] Add store regression for intermediate idle; finalize background groups at logical TurnEnded.
- [x] Update adapter pin/lock/manifest to the verified release and bundled SDK; validate pin tooling.
- [x] Run host, v2 integration, store/background tests, typecheck and strict workspace clippy sequentially.
- [x] Review diff, update documentation and publish branch changes.

Validation: host library 191 tests, v2 actor 5, session library 223, store 111, prompt queue 49; adapter manifest check, TypeScript and strict workspace/all-target Clippy. Native delivery usage aggregation preserves both SDK boundaries, unknown cache counts and per-model totals. No services restarted.

## Rebase integration — 2026-12-07

Rebased on upstream main `9cebed6021cccf1cffd999090b335a3d93f1f9e1`
(0.10.0 preparation). Retain SDK 5.6.1/schema 1.22.0, Node 24.23.0,
Codex ACP 2.13.0 / CLI 0.174.0 and Claude SDK 0.3.336 from main. The
adapter-only change is Claude ACP 0.114.0 → 0.115.0. Append the ACP migration
after the upstream peer, standalone-start, plugin-index and external-inbox
migrations. Keep standalone saved-default inheritance with protocol explicitness
false because its strict tool input does not expose a protocol field.

Fresh integration validation: workspace/all-target check, 761 Rust tests,
2950 web tests, production web build, TypeScript, both generated-file checks,
adapter manifest check and strict workspace/all-target Clippy passed. Source
review found no additional integration blockers. Full platform release
qualification remains external acceptance; local checks ran on Linux.

## CI completion follow-up

Rebased again onto `6c80a34b` (operator queue resume confirmation). Historical
migration fixtures now rewind ACP objects before older schema rollbacks. The
owner-isolation audit covers both new SQL modules; parameter comparisons use its
standard whitespace format without changing predicates. Browser fixtures compile
one shared host in an isolated global setup, retaining CI compiler profile
settings, outside browser hook deadlines.

Fresh local validation: affected historical migration suites (237 tests), SQL
owner audit (4), compiler environment regression, full browser suite (209 passed,
15 skipped), web unit suite (2951), session library (229), prompt queue (51),
TypeScript and strict workspace/all-target Clippy. Final server CI is required
before removing draft and requesting Marcin's review and merge.
