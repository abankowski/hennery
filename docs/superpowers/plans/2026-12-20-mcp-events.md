# Outbound MCP Events Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver Hennery session events to external agents without model polling, with useful redacted Claude beta diagnostics.

**Architecture:** Durable collector projection and subscriptions, webhook worker, and HTTP event streams share one event catalog. Existing OAuth scope checks remain authoritative. The Claude adapter implements the MCP 2026 HTTP profile rather than relabelling legacy responses.

**Tech Stack:** Rust, Axum, SQLite, Tokio, kernel egress, established webhook signing library.

**Spec:** docs/superpowers/specs/2026-12-20-mcp-events-design.md

## Global Constraints

- Payloads exclude transcript and secrets; diagnostics exclude callbacks, tokens, signatures and arbitrary client text.
- Stable event IDs; at-least-once delivery; no claim that callback acceptance proves a model acted.
- No live deployment, account mutation or external messaging.
- Claude beta must log bounded correlated protocol/stream lifecycle and failure categories.

## Review Focus

- Revocation during delivery stops future sends and clears protected destinations.
- Callback verification races preserve events committed during verification.
- Secret rotation does not replay acknowledged events.
- Streams cancel on disconnect and do not exhaust ordinary request permits.
- Experimental protocol mismatches produce useful diagnostics without content leakage.

### Task 1: Durable outbound Events and client adapters

**Files:** Create `crates/hennery-sessions/src/external_events*.rs` and SQL migration; modify external_mcp.rs, lib.rs, store.rs, external OAuth consent, collector startup; add focused unit/integration tests and operator documentation.

**Interfaces:** Consume committed EventDto facts and existing external identity/session scope checks. Produce events/list, events/subscribe, events/unsubscribe, events/stream and 2026 server discovery through the external MCP endpoint; startup webhook dispatcher and owner diagnostics.

- [x] Write and run failing tests for projection, idempotency, authority, callback handling and protocol profiles.
- [x] Implement durable projection and subscription transitions with bounded queues and retries, protected webhook credentials, supported Events transport adapters and redacted tracing.
- [x] Run focused tests, existing external MCP/OAuth regressions, formatting and compilation; correct failures.
- [x] Document client configuration, diagnostic fields, protocol revision and limitations; commit changes by explicit paths.
- [x] Independently review full change, fix important findings and rerun affected tests.

## Execution ledger

User authorized implementation, including additional Claude debug logging. Use subagent-driven implementation followed by independent review. Exact Claude beta delivery compatibility requires a real-client acceptance test; local tests prove protocol behavior only.

Final review approved after correcting expired-incarnation quota admission and suspended/verifying retention gaps. Final external Rust regressions: 81/81; frontend consent: 19/19 and typecheck; existing HTTP/stdio integration: 8/8. Actual Claude/ChatGPT conversation wake-up remains unverified. Operator configuration and limitations: `docs/mcp-events.md`.
