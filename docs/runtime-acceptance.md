# Repeatable managed-runtime acceptance

Decision, 2026-11-04: use owned native hosts with local provider credentials.
Routine coding sessions and CI use unit/contract tests and fake agents. They
must not start real agent sessions, including the synthetic-provider MCP probe.
Only the operator or separately configured automation in the operator's Hennery
runs real acceptance. Keep credentials off GitHub Actions. Each host runs the same driver from its
own clean checkout of the candidate commit, with its own Cargo target directory.
Use macOS arm64, glibc Linux arm64 and glibc Linux x64 hosts; the driver does not
provision containers or emulators. Keep the host/toolchain prepared between pin
updates so a release does not become an environment-repair exercise.

Inspect the fixed plan without credentials or downloads:

```sh
nix develop .#release -c python3 packaging/runtime_acceptance.py plan
```

On each host, supply explicit source credential files (JSON objects) and a new
private output directory. For example, on Linux x64:

```sh
nix develop .#release -c python3 packaging/runtime_acceptance.py run \
  --allow-real-agents \
  --platform linux-x64 \
  --claude-auth /private/credentials/claude.json \
  --codex-auth /private/credentials/codex.json \
  --output .superpowers/runtime-acceptance/candidate-linux-x64
```

The driver requires explicit real-agent opt-in and refuses CI execution,
a mismatched host platform, dirty/untracked source or an
existing output directory. It compiles both integration test binaries once,
installs the embedded candidate with the production installer into a new
scratch runtime, verifies the manifest/platform and Node version, and runs:

- the eight synthetic-provider ACP/CLI MCP source-policy cases;
- sixteen opt-in invocations, including all four delegation pairs with their
  existing lifecycle assertions, provider/usage/tool tests and real Codex deletion.

The synthetic-provider MCP fixture explicitly selects Manual (`default`)
permission mode and verifies it after every session create/load. Tool approvals
still use `allow_once`; Auto mode's separate permission evaluator is outside
this routing fixture. All eight source-isolation and collision checks remain.

No test limits or assertions are relaxed. Tests execute directly from Cargo's
reported binary paths, without rebuilding for each row. A successful invocation
must report one actual passing test; a renamed or missing test cannot pass with
zero tests. The first failing case stops the driver and retains prior results.
There is no automatic retry hiding a first failure.

Each invocation uses a temporary HOME/XDG environment. The existing Rust harness
copies explicit source credentials into its own private test homes; the driver
never writes the originals. Local raw test output is temporary and credential
strings are redacted before retaining logs. The output root is mode 0700 and
logs/report are mode 0600. Captures remain private; do not upload this directory
or agent payloads to CI artifacts. Delete test-owned runtime payloads after
inspection; nothing in that output directory is needed by a real host service.

`report.json` binds results to the source commit, platform and SHA-256 digests
of the manifest, both adapter locks, Cargo.lock and flake.lock. A running or
failed report is not acceptance. Require successful reports for the same source
and inputs from all three hosts before merging a pin bump. The Codex source and
deletion-contract audit in `packaging/README.md` remains a separate requirement.
No report authorizes release publication or reuses qualification for new inputs.

Pin bumps move through code-ready and externally accepted states separately.
The coding session reports a missing external result and hands off; it neither
starts real agents nor polls indefinitely for the operator's acceptance. The
existing pin-bump acceptance requirements remain, but execution belongs to the
operator's separate workflow. This amends earlier instructions that assigned
real-agent execution to the coding session or pins CI.

Coding sessions can consume the operator's three private reports without
starting agents. The verifier reads expected input digests from the requested
Git commit and requires every required case on all three distinct platforms:

```sh
nix develop .#release -c python3 packaging/runtime_acceptance.py verify \
  --sha <full-candidate-SHA> \
  --report /private/acceptance/macos/report.json \
  --report /private/acceptance/linux-arm64/report.json \
  --report /private/acceptance/linux-x64/report.json
```

The reports are trusted operator evidence, not cryptographically attested host
execution. Only distribute the compact reports through the operator's private
workflow; full logs, captures, installed runtimes and credentials stay on hosts.

This PR supplies the driver, not host provisioning or a live three-host result.
Each owner must run it where the intended provider credentials are available.
Run its offline regressions with `nix develop .#release -c python3 -m unittest
discover -s packaging/tests -p test_runtime_acceptance.py`.

## Strict Claude v2 steering supplement

`packaging/steering_acceptance.py` is an operator-only supplement for the exact
managed Claude native strategy: the adapter package and version that
`crates/hennery-host/manifest.json` pins at the candidate SHA, read at run time
and recorded in the report. It exercises the adapter wire contract; it does not
certify the deployed host, install adapters, or recover workers.

The host recognises that strategy by exact identity, from the list in
`crates/hennery-host/native-steering.json`; the adapter does not advertise
`_meta.steering` under ACP v2. A pin outside the list drops managed Claude
sessions to ACP v1 and fails strict v2 with `acp_v2_feature_gap`. The pins
workflow checks the list first, and locally:

```sh
python3 -I packaging/steering_pin.py check
```

A successful run of this supplement on a release is what adds its version to
the list, in the same PR as the pin. The pin-bump bot never adds one: it opens
the bump as a draft when the version is missing.

No configured acceptance automation was found in the repository workflows or
local user services during the 2026-12-13 audit. This does not establish the
state of other hats or hosts.

Inspect without credentials, downloads or provider calls:

```sh
nix develop -c python3 packaging/steering_acceptance.py plan
nix develop -c python3 -m unittest discover -s packaging/tests -p test_steering_acceptance.py
```

Only Marcin or separately approved automation runs the following from a clean
checkout of the candidate SHA (the SHA is recorded in the report). Supply the
candidate's already installed managed Node and Claude adapter, and an explicit
local disposable auth JSON. The runner copies that auth only into a temporary
private home; it never uses the production home. Paths below are placeholders:

```sh
nix develop -c python3 packaging/steering_acceptance.py run \
  --allow-real-agents \
  --node /private/candidate-runtime/node/bin/node \
  --adapter /private/candidate-runtime/claude/node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js \
  --claude-auth /private/disposable-auth/claude.json \
  --output .superpowers/steering-candidate
```

The fixed suite requires protocol 2, the exact identity without an advertised
extension, confirmed bypassPermissions, an active streaming response, steering
acknowledgement and marker before idle, cancelled idle after cancellation, and
a new idle prompt. A separate Manual (`default`) session must hold a Write
permission open for two seconds without acknowledging the steer, then deliver
the marker after permission denial, without creating the file. Both sessions
close explicitly. Any timeout, unexpected permission, missing marker or mode
clamp fails; there are no retries. A model declining the Write before requesting
permission is a failed qualification, not evidence that deferral works.

The new private output directory retains only a compact report with source and
input digests, Node version and outcome. Raw wire and provider output are not
retained. A failed/running report never qualifies anything. Keep the report in
the operator's private evidence workflow. This supplement does not replace the
three-platform runtime suite above or claim cryptographic runtime attestation.

Also run the candidate's offline host driver and actor cases (no credentials):

```sh
nix develop -c env CARGO_BUILD_JOBS=2 cargo test -p hennery-host --lib acp_driver::tests
nix develop -c env CARGO_BUILD_JOBS=2 cargo test -p hennery-testkit --test host_v2
```

Before deployment, the operator still needs a scratch managed-host canary from
the same candidate: confirmed `acp_protocol=2`, no fallback, confirmed
bypassPermissions, active-turn steering receipt, resulting marker and a single
logical TurnEnded. A queued prompt is not evidence of steering. Send steering
against the active turn id and retain the durable request/result correlation.
Then verify cancel, idle steering returning PromptRequired, and explicit close.
Do not run this against the watcher or create a replacement worker as a probe.
No live deployment or controller recovery is authorized by a successful report.

Native `Injected` means receipt of a `messageId`, not proof of model execution.
Permission deferral is supported; interruption of permission UI is not required.
The host refuses a stale/idle turn before sending. Native ACP cannot provide the
extension's atomic `idleBehavior: promptRequired` across a racing remote idle;
the exact-version strategy deliberately supports delivery across that boundary.
Advertised `_session/steering` retains precedence. Unknown identities and strict
v2 feature gaps still fail closed.

## Grok Build usage and background subagents supplement

The Grok usage change (design `docs/superpowers/specs/2026-12-27-grok-usage-
design.md`) is qualified offline against the wire shapes of Grok Build
1.0.116 recorded by the operator's probe on 2026-12-27: the host reads
`result._meta.usage` only when the adapter advertised `_meta.grokShell`
(`hennery-host --lib usage::tests`), projects `_x.ai/session_notification`
into rows without passing the notification (`session::grok::tests`), the
collector counts the rows by start turn and the wakes into the session
(`hennery-sessions --test grok_usage`, `--lib usage:: background::`), and the
view pins that a subagent's streamed text joins the root's reply
(`hennery-view --test rules a_child_chunk`). No test starts Grok.

Before a release that changes any of these paths, the operator runs one real
Grok session with a background subagent on a scratch host and confirms:
the entry appears at spawn and ends with the subagent's status, the session
reads Background and is not parked until the wake's `turn_completed`, the
Usage panel shows the turn's cost and model row, and a subagent that ended
inside its turn says "included in the counts above". Not qualified by the
probe, to watch for: a prompt sent during the wake, a `subagent_finished`
with `will_wake: false`, a subagent's error or cancellation, the shape of
`subagent_progress`, and Grok `status` words other than `completed`.

A second probe settles the two shapes the code accepts both ways. Prompt
Grok to run two subagents in the background at once (both with
`will_wake`), and record, with the wire order and times: whether the prompt
response's `_meta` carries a `promptId` (or any field equal to the
`turn_completed.prompt_id`); whether `_x.ai/queue/changed` comes at the
start of the operator's own prompt and what its `runningPromptId` is then;
how many root `turn_completed` frames with distinct `prompt_id` follow the
two `subagent_finished` (one for both, or one each) and whether a
`queue/changed` with the next `runningPromptId` precedes each; and whether
the root's `turn_completed` precedes or follows the JSON-RPC response. The
expected reading in Hennery: `wakes` equal to the number of wake turns,
their tokens once, the session Background from the first `will_wake` to the
last wake turn's end, and the prompt's turn counted once in
`reported_turns`.
