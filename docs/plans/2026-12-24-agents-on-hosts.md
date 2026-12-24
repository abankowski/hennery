# Agents on hosts: Grok beside Claude and Codex

Design: `docs/design/redesign-2026-12/SPEC.md` §9.1 on the fork's
`design/ui-redesign-2026-12` (commit dd2686e2), boards `GrokOff`, `GrokSetup`,
`GrokSetupDark`, `GrokFail`, `GrokPhone`, `CodexOff`, and the changed
`AgentAll`, `SettingsHosts`, `HostsPhone`, `SettingsPhone`.

Goal: the owner turns an agent on for a host in Settings, and the host
downloads the version pinned in its own Hennery release. Grok gets the same
pages and places as Claude and Codex. Today Grok needs
`hennery host adapters update --use-cli grok=<path>` and a host restart (#510).

## Stage 0: what Grok 1.0.116 really does

Checked with `@xai-official/grok@1.0.116` installed into `/tmp/grok-probe`
(`npm install --ignore-scripts`), its `bin/grok.br` decompressed by hand, and
run with `HOME`/`GROK_HOME` under that directory. Nothing was signed in.

1. **Sign-in over ACP: yes.** `initialize` answers
   `authMethods: [{id: "grok.com", name: "Grok"}]`; `session/new` without a
   login answers JSON-RPC error `-32000 "Authentication required"` (ACP's
   `AUTH_REQUIRED`, which the host already maps to `agent_not_logged_in` and
   the catalog probe to `auth_required`). `grok login` exists (`--oauth`,
   `--device-auth` for headless hosts); there is no status command
   (`grok usage` answers "can't show your plan's usage here yet").
   *For the UI:* "Check again" is the existing catalog probe
   (`POST /api/hosts/{id}/runtime-catalog?refresh`): a probe that fails with
   `auth_required` means "not signed in", one that answers means "signed in";
   the host remembers the last answer per agent and reports it. Doctor keeps
   "login not verified automatically" for Grok and points at
   `hennery host login grok`.
2. **MCP servers per hat: not verifiable.** `session/new` takes `mcpServers`
   (`mcpCapabilities: {http, sse}`), but Grok merges them with
   `~/.grok/config.toml`, `./.grok/config.toml`, `~/.claude.json`, `.mcp.json`
   and plugins (`grok inspect`, README "MCP Servers"), and the binary has no
   strict flag (no `strict`/`strictMcp` string; `auto_update` is there, so the
   grep works). With no login the merge could not be observed end to end.
   *For the UI:* Grok stays `Profile::Generic`, `mcp_isolation: none`, so it
   keeps getting Hennery's servers in the default hat only, and the agent
   page says so ("Not known yet"). A later verification could read Grok's
   `_x.ai/mcp/servers_updated` notification, which lists what it loaded.
3. **Plan limits: no.** No `quota/status` or `auth/status` method in the
   binary; `grok usage` without a session id needs Grok's background service
   and refuses. **Skills: yes.** Grok reads `~/.grok/skills/`,
   `./.grok/skills/`, `<repo>/.grok/skills/` and `~/.claude/skills/`
   (README "Skill Locations"), plus `[skills] paths` in `config.toml`. Hennery
   already links synced skills into `~/.claude/skills`, which Grok reads;
   `~/.grok/skills` is added as a third agent directory when `~/.grok` exists.
   *For the UI:* Usage says Grok reports no plan usage; skills need no words.
4. **Self-update: no, when run from Hennery's directory.** `grok agent
   --no-leader stdio` logs `stdio auto-update skipped: not the managed install`
   (`--debug-file`), both with and without `GROK_MANAGED_BY_NPM=1`; it never
   wrote `~/.grok/bin`. `grok update --check --json` reports
   `installer: "internal", autoUpdate: null`. `--no-auto-update` is not a flag
   of 1.0.116 (`grok help`); `[cli] auto_update` in the user's `config.toml`
   governs the TUI's launch check. The host runs the binary by absolute path
   from its own directory, which Grok does not treat as its managed install.
   *For the UI:* "Later versions come with Hennery updates" holds.

Other facts: the npm package is a Node launcher with a `postinstall` script
(refused by the pins generator by rule) over six platform packages; the
platform package holds only `bin/grok.br` (brotli, 62 MB; 218 MB decompressed)
and no scripts. Grok talks to `cli-chat-proxy.grok.com` at start. Credentials
live in `$GROK_HOME/auth.json` (`~/.grok`), shared with the user's terminal.

None of this undermines the design; the "not known yet" line of §9.1 stands.

## Decisions

- **Programs, not adapters.** Grok is a native program, not a Node script with
  an npm tree, and it must not be in the pinned set (every host would download
  it, and a toggle would rebuild the set). The manifest gets a `programs`
  section: per program, the version and per platform the platform package
  (URL, SRI integrity, sizes), the compressed file inside it and the sha256
  and size of the decompressed binary. `hennery-pins generate` computes the
  last two from the registry's tarballs. The host installs a program into
  `adapters/programs/<agent>-<version>-<platform>-<hash>/`, staged then
  renamed, after checking the tarball's digest, decompressing with a size
  bound and checking the binary's sha256. A failed download or a wrong digest
  leaves nothing current.
- **Switches on the host.** `host.toml` `[agents]` records `name = true|false`.
  Default: `claude`, `codex` on, `grok` off; a `grok` with a `--use-cli` path
  counts as on and keeps that program. A host started with `--agent` has a
  fixed list.
- **Live roster.** The host's agent list becomes a shared, replaceable
  roster (`HostConfig::roster`) rebuilt on every switch change; no restart,
  running sessions keep their adapters.
- **Protocol.** `Capability::AgentSwitch`. Collector to host: `ListAgents
  {request_id}` and `SetAgent {request_id, agent, enabled}`, the only fields.
  Host to collector: `Agents {request_id?, fixed, agents: [AgentReport]}`
  with name, enabled, state (`off`, `downloading` with progress, `ready`,
  `failed` with a reason), version, download size, sign-in (`ok`, `missing`,
  `unknown`), CLI kind, MCP isolation and runtime profile. The host sends
  `Agents` only on a connection where the collector asked (an older collector
  never sees it); the collector sends the new frames only to a host that
  announces the capability. The host accepts only names of its compiled
  manifest (and its `--use-cli` Grok), and takes everything else from there.
- **Collector.** The last report per host is stored in a schema component of
  its own (`host_agents`), so an offline host still shows what it ran.
  `HostItem` carries it (`agents`, `agents_fixed`); `PUT
  /api/hosts/{id}/agents/{agent}` `{enabled}` is operator-only with step-up,
  never reachable from plugins or MCP clients.
- **Sign-in.** `hennery host login <agent> [-- args]` runs the agent's own
  sign-in with the program the host uses: `claude auth login`, `codex login`,
  `grok login`. Hennery reads, sends and stores no password, token or code.
- **UI.** Grok after Codex in the menu, "Off" while on for no host; a Hosts
  tab on every agent page, and only the Hosts section while the agent is ready
  on no host; host rows with the seven states; a confirmation before turning
  an agent off where sessions use it; the Hosts page says which agents a
  host runs; New session, "Use X instead", Jump to, hat pages and `loginSteps`
  take the agents from the hosts' reports, never from a fixed list.

## Stages

1. Host: manifest `programs`, pins and generator, program installer, `[agents]`
   switches, live roster, `~/.grok/skills`.
2. Protocol and collector: capability, frames, store component, REST.
3. `hennery host login <agent>`; doctor and `loginSteps`.
4. Web: menu, agent page Hosts tab and states, dialog, phone, Hosts page,
   New session, "Use X instead", Jump to, hat pages.
5. README, CHANGELOG, e2e, captures.

Not checked (needs an account): that Grok's `session/new` returns the
servers the host passes, how it merges them with the user's own, whether
`grok login --device-auth` completes on a host without a browser.
