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
(`npm install --ignore-scripts`), its `bin/grok.br` decompressed by hand and
run with `HOME`/`GROK_HOME` under that directory (signed out), then on the
operator's own login on this host (signed in, the user's home untouched).
Test MCP servers were a 30-line stdio server in a temporary project folder.
The public source (github.com/xai-org/grok-build, a monorepo sync whose
crate versions say 1.0.45) is the same generation as the binary: its
strings `x.ai/folder_trust/request`, `mcp_merge_managed` and
`GROK_CONFIG_PATH` are in 1.0.116; it is read as evidence of the rules,
not as the exact revision.

1. **Sign-in over ACP: yes.** `initialize` answers
   `authMethods: [{id: "grok.com", name: "Grok"}]`; `session/new` without a
   login answers JSON-RPC error `-32000 "Authentication required"` (ACP's
   `AUTH_REQUIRED`, which the host maps to `agent_not_logged_in` and the
   catalog probe to `auth_required`). The extension request
   `_x.ai/auth/info` answers `methodId: null` signed out and the method id
   (with the account's name) signed in, with no session. `grok login` exists
   (`--oauth`, `--device-auth` for headless hosts); there is no status
   command. *For the UI:* "Check again" is the existing catalog probe
   (`POST /api/hosts/{id}/runtime-catalog?refresh`), which answers
   `auth_required` or a catalog; the host remembers the last answer per
   agent and reports it. Doctor keeps "login not verified automatically"
   for Grok and points at `hennery host login grok`.
2. **Catalog after sign-in: yes.** With the operator's login, `session/new`
   answers models (`grok-4.7`, `grok-4.7-build-fast`, `grok-4.6`,
   `grok-4.5`) and `configOptions`; Hennery's own live probe
   (`grok_live_catalog`, `GROK_BIN=…`) passes, so "signed in" is what a
   probe that answers means.
3. **MCP servers per hat: not isolable.** What was seen signed in: a server
   passed in `session/new` `mcpServers` loads (`_x.ai/mcp/init_progress`,
   `_x.ai/mcp/server_status name: fromhost, status: ready`,
   `mcpToolCount: 1`); the test project's `.grok/config.toml` and
   `.mcp.json` servers (2, which `grok inspect` lists) did not load, because
   the temporary folder is not trusted (`filter_untrusted_project_mcp`,
   `managed_mcp.rs`). The operator's own files hold no MCP server (0 in
   `~/.grok/config.toml`, 0 in `~/.claude.json`), so a user-level merge
   could not be seen; the source merges, for every session, the user
   `config.toml` `[mcp_servers]`, plugin servers, `~/.claude.json` and
   `.mcp.json` (compat) and, in a trusted folder, the project's
   `.grok/config.toml` and `.mcp.json`, then admits the client's servers
   (`resolve_session_mcp_servers`, `session_merge.rs`). What blocks a
   per-process switch, concretely: the `GROK_CONFIG`/`GROK_CONFIG_PATH`
   overlays are merged over the user config and can add, not remove (a
   `[mcp_servers]` entry in an overlay file did not even load); the only
   off switches are user-owned state (`mcp_preferences`, disabled names in
   `$GROK_HOME`) and root-owned managed settings (`project_mcp` policy pin,
   `/etc/grok`), neither of which Hennery may write; `session/new` `_meta`
   takes only `mcpConfig`, a per-server init strategy; and `GROK_HOME`
   moves `auth.json` with it (`default_auth_path`), so a Hennery-owned home
   would need the credentials copied, which is out. *Decision (confirmed by the
   dispatcher):* Grok stays `Profile::Generic`, `mcp_isolation: none`,
   Hennery's servers in the default hat only, on a par with Codex, whose
   isolation is `none` too; the interface says of Grok what it says of
   Codex, with no words of its own. "Isolation by observation" (Grok reports
   what it loaded in `_x.ai/mcp/server_status`) is out of scope.
4. **Plan limits: yes, as an extension.** `_x.ai/billing` answers
   `config.creditUsagePercent`, `currentPeriod {type, start, end}` (the type an
   enum name such as `USAGE_PERIOD_TYPE_WEEKLY`, seen live),
   `prepaidBalance`, `billingPeriodStart/End` and `subscription_tier`
   (signed out: `-32000 Authentication required`). No `quota/status` or
   `auth/status` method of the adapters' kind, and `grok usage` without a
   session id refuses ("can't show your plan's usage here yet"). *Decision
   (dispatcher):* in scope as stage 4b, after the web: the host maps
   `_x.ai/billing` into the existing `quota_status`, with the usage percent,
   the period, its reset and the plan's name only, never the balance or any
   amount; no answer, or another shape, means no tile and never a session
   error. The tile in the rail, the Usage page and New session then work as
   for the other agents.
   **Skills: yes.** Grok reads `~/.grok/skills/`, `./.grok/skills/`,
   `<repo>/.grok/skills/` and `~/.claude/skills/` (README "Skill
   Locations"), plus `[skills] paths` in `config.toml`. Hennery links synced
   skills into `~/.claude/skills`, which Grok reads; `~/.grok/skills` is
   added as a third agent directory when `~/.grok` exists.
5. **Self-update: no, when run from Hennery's directory.** `grok agent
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
  fixed list. A switch on is recorded only once the program is installed, so
  a failed first download leaves the host as it was; turned off while the
  download runs, the program lands installed but off. Older versions go at
  the next host start only: Grok starts itself again from its own path (its
  sandbox, its leader, its workers), so a version a live session runs stays.
- **Hennery updates.** When a release pins a newer program version, a host
  with the program switched on downloads it in the background after its
  start, without holding up the start or the other agents, shown as
  `downloading`; a failure is `failed` with "Try again". Until the download
  lands the newest installed version keeps running (and starting sessions),
  as an adapter set does when the pinned one is not installed yet.
- **Live roster.** The host's agent list becomes a shared, replaceable
  roster (`HostConfig::roster`) rebuilt on every switch change; no restart,
  running sessions keep their adapters.
- **What a report says.** Each agent's report carries, beside its switch
  and state, `launchable`: whether the host can start it now, whatever a
  download does, so an installed version keeps serving New session, the
  Hosts page and "Use X instead" while a newer pinned one downloads or
  failed to. During a first download the report is `downloading` with the
  switch it lands with (`enabled`), off at once when turned off meanwhile.
- **A switch during a download.** A first download (nothing launchable
  yet) takes the switch once it lands; a switch that arrives while the
  landing is being written is taken right after, so none is lost. An
  upgrade download (an installed version runs meanwhile) records an off
  at once: new sessions are refused, the download finishes with the
  program off, and a failed download leaves it off.
- **Sign-in as seen.** A start refused as `agent_not_logged_in`, or a turn
  ended for `auth_required` (an expired login shows at the first prompt,
  not at a resume), means not signed in; a completed turn means signed in;
  a start alone proves nothing. Once a program lands switched on, the host
  probes its sign-in once itself (the same probe as "Check again"), so the
  row says "Sign in" or "Ready" rather than "not checked"; unchecked shows
  one line and a small "Check sign-in", the terminal command only when
  missing.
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
4b. Host: `_x.ai/billing` as `quota_status` for Grok (percent, period,
   reset, plan name).
5. README, CHANGELOG, e2e, captures.

Done: stages 0 to 5 on `feat/agents-on-hosts` (the fork). The browser
checks run the real path on a real host and collector: a managed host whose
packages come from a loopback server and a debug build's manifest
(`HENNERY_ADAPTER_MANIFEST`, read by debug builds only) that pins the
scripted stand-in agent as the program, brotli-compressed as xAI ships
Grok. The real Grok download is checked by the host's own checks
(`programs::install` with the embedded digests) and by hand on this host;
its sign-in step and readiness need an account the checks do not have.

Not checked: a user-level `[mcp_servers]` or plugin server merging into an
ACP session (the operator's files hold none, and they are not to be
changed); project servers in a trusted folder (trusting one writes
`~/.grok`); whether `grok login --device-auth` completes on a host without a
browser.
