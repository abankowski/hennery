# Agents on hosts: turn Claude, Codex and Grok on per host, Grok pinned like the others

Branch `feat/agents-on-hosts` (fork abankowski/hennery), head `4d312364`, on upstream `main` at c357feaf. Design: `docs/design/redesign-2026-12/SPEC.md` §9.1 (boards GrokOff, GrokSetup, GrokSetupDark, GrokFail, GrokPhone, CodexOff, AgentAll, SettingsHosts, HostsPhone, SettingsPhone). Plan with the stage-0 evidence and every decision: `docs/plans/2026-12-24-agents-on-hosts.md`. Captures of the finished screens: branch `feat/agents-on-hosts-shots`.

## What

- **A switch per agent per host.** Settings › Claude / Codex / Grok has a Hosts tab: each paired host with a switch. Turning an agent on makes the host download the version pinned in its own release, check it and keep it beside the managed adapters, with no host restart. Off keeps new sessions from using it there; running sessions, the history and the sign-in stay. `PUT /api/hosts/{id}/agents/{agent}`.
- **Grok Build pinned like Claude and Codex.** `manifest.programs` pins `@xai-official/grok` 1.0.116 as its platform packages (brotli-compressed binaries, as xAI ships them), with the digest and size of the decompressed program; `hennery-pins generate` computes them. Off by default. Later versions come with Hennery releases: a host with Grok on downloads the newly pinned version in the background after it starts and runs the installed one meanwhile.
- **Where every agent stands**, reported by the host (`agents` frame: switch, state off/downloading/ready/failed, `launchable`, progress, version, sign-in ok/missing/unknown), stored by the collector (`host_agents`), shown on the Hosts page ("Runs Claude, Codex"), New session (only what the host can start) and the Settings menu ("Off" for an agent on no host).
- **Sign-in in a terminal only.** `hennery host login <agent>` runs the agent's own sign-in with the program the host uses (own CLI, bundled CLI or installed program). The host checks the sign-in once a program lands switched on (the same catalog probe as "Check again") and learns from sessions: a start refused as not logged in, or a turn that ends `auth_required`, means signed out; a completed turn means signed in. A start alone proves nothing.
- **Grok's plan usage** from its `_x.ai/billing` extension as the existing `quota_status`: usage percent, period and reset, plan name. Never a balance or amount. No answer, or another shape, means no tile, never a session error.
- Skills are linked into `~/.grok/skills` too, where `~/.grok` exists. Doctor points at `hennery host login grok`.

## Why

Grok was an opt-in "bring your own binary" (`--use-cli grok=<path>`); Claude and Codex came with the host and could not be turned off per host. The owner had no place to see which host runs what, and sign-in state surfaced only as a failed session. §9.1 makes all three agents one thing: pinned by the release, switched per host by the owner, signed in on the host.

## The boundary

- Hennery never reads, sends or stores a password, token or code. The login command execs the agent's program with the host's secrets stripped from the environment and reads nothing back. The sign-in state is only "the probe answered" or "the probe said auth required".
- The collector sends the host an agent's name and on/off, nothing else: no path, version, URL, digest or command (`CollectorFrame::SetAgent { request_id, agent, enabled }`). The host accepts only a name its own manifest pins (or an own-CLI standing); a host started with explicit `--agent` commands has a fixed list and refuses every switch (`fixed_agents`). The REST route is operator-only with step-up; neither agents nor MCP clients can reach it.
- A download that fails leaves the host as it was: the switch is recorded only once the program is installed and checked (digest before and after decompression, one `--version` run), staging is removed on failure, the `.part` file may stay for a resume. Running sessions are never interrupted: an installed version keeps running while a newer one downloads, and older versions are collected only at host start.
- No kernel, gateway or `user_version` migration list grows: `host_agents` is its own schema component.

## Compatibility

- Existing users see no change: Claude and Codex on, Grok off; `grok=<path>` with `--use-cli` keeps working as an own-CLI standing that stays on; explicit `--agent` lists are unchanged.
- Old host, new collector: the collector sends `list_agents`/`set_agent` only to a host that announces `agent_switch`; without it the UI shows "Update needed" and the switch route answers `host_needs_update`; New session falls back to the agents the host's MCP delivery names.
- New host, old collector: the host sends an `agents` frame only after the collector asked on that connection; an old collector ignores the capability it does not know and never asks. `AgentReport` fields are `serde(default)`; `AgentState`/`AgentAuth` take unknown values as `failed`/`unknown`.

## Tests

- Rust: `cargo nextest run --workspace`: 3743 passed, 21 skipped. Among them: the pins generator and manifest validation, the brotli program installer (bounded, digest, staging, free space), the roster (first download, two quick clicks, off during a download, off during an upgrade download, disconnect during a download, upgrade after start, failed install, post-install sign-in hook), the collector's `host_agents` store and switch route, the owner-filter SQL audit, host–collector connection tests, `hennery host login`, the Grok quota mapping.
- Web: `vitest`: 3197 passed in 193 files. Playwright (`CI=1 npx playwright test --project=chromium`): 215 passed, 214 skipped (the capture specs without their environment), 0 failed, including `agents-on-hosts.spec.ts`: a real host and collector, a managed host whose packages come from a loopback server and a debug-only manifest (`HENNERY_ADAPTER_MANIFEST`), the scripted stand-in agent pinned as the program, brotli-compressed as Grok is: off, downloading with progress, the sign-in step from the host's own check, "Check again" → ready, Hosts "Runs Grok", New session, off, on again without a download. No report is mocked.
- `cargo clippy --workspace --all-targets -- -D warnings` and `cargo fmt --check` clean.
- Live, on a temporary collector and host with the embedded manifest and registry.npmjs.org, with the operator's existing Grok login (not read by Hennery): turned on in the UI, 59 MB downloaded and checked, "signed in" from the host's own probe, a Grok session answered one prompt, the usage tile showed the plan (weekly window, percent, reset), turned off (the running session kept going, as the dialog says), turned on again with no download; `hennery host login grok -- --help` ran the installed program. Grok itself rewrote its own files under `~/.grok` during the session (its token refresh and caches), as any Grok session does.

## Not checked

- Grok's merge of user-level and plugin MCP servers (the account used has none) and project servers in a trusted folder: per-hat MCP isolation is not achievable for Grok (the plan records why), so Grok stays `Profile::Generic` with `mcp_isolation: none`, as Codex.
- `grok login --device-auth` on a host without a browser (not run: no sign-in was performed).
- Real readiness after a first sign-in on a fresh host needs an account the automated checks do not have; the live run used an existing login.
- macOS and linux-arm64 packages are pinned by digest from the registry and verified by the installer's tests on this platform only.

🤖 Generated with [Claude Code](https://claude.com/claude-code)
