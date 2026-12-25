// Which agents a host can start (frontend spec §7). Everything the New
// Session form knows about a host's agents comes through `agentsOf`.
import type { AgentReport, HostItem } from '../generated/protocol'
import { agentLabel } from './agent'

// The host's report of its agents is `HostItem.agents` (redesign 2026-12
// §9.1); what follows is the picker's own view of it.

/** Whether the agent is signed in on its host: `unknown` when the host has
 *  not checked. */
export type AgentAuth = 'ok' | 'missing' | 'unknown'

/** Which CLI the agent runs. */
export type AgentCli = 'bundled' | 'override' | 'given'

/** One agent of a host. */
export interface AgentInfo {
  /** The profile name: what `StartSessionRequest.agent` takes. */
  agent: string
  /** Launchable as configured. */
  available: boolean
  auth: AgentAuth
  cli: AgentCli
  adapter_version?: string
  /** `false`: it takes no images. Absent: not probed, so images are
   *  allowed and the server's 409 `images_unsupported` stays the guard. */
  images?: boolean
  /** Why it is unavailable, or a caveat, in the host's words. */
  note?: string
}

/** What the form may offer on one host. */
export interface HostAgentChoices {
  agents: AgentInfo[]
  /** The form also takes an agent name typed by hand ("Other…"). */
  other: boolean
}

/** What a host reports of an agent, as the picker and the pages read it
 *  (redesign 2026-12 §9.1): a host from before the reports (no `agents`)
 *  runs what its `mcp_delivery` names, else the two built-in profiles. */
export function reportsOf(host: Pick<HostItem, 'agents' | 'mcp_delivery'> | undefined): AgentReport[] {
  if (host?.agents) return host.agents
  const names = Object.keys(host?.mcp_delivery ?? {})
  return (names.length > 0 ? names : ['claude', 'codex']).map(agent => ({
    agent, enabled: true, state: 'ready' as const, launchable: true, auth: 'unknown' as const, own_cli: false,
    mcp_isolation: host?.mcp_delivery?.[agent] === 'isolated' ? 'claude_strict' as const : 'none' as const, runtime_profile: 'unknown' as const,
  }))
}

/** Whether `report` can start a session now: what the host says it can
 *  launch, whatever a download of a newer version is doing. */
export function launchable(report: AgentReport): boolean {
  return report.launchable
}

/** The agents a host can start, by name. */
export function agentsRunning(host: Pick<HostItem, 'agents' | 'mcp_delivery'> | undefined): string[] {
  return reportsOf(host).filter(launchable).map(r => r.agent)
}

/** The hosts where `agent` is on (ready, downloading or failed, not off):
 *  "Off" in the menu while there is none. */
export function hostsWith(hosts: readonly HostItem[] | null, agent: string): HostItem[] {
  return (hosts ?? []).filter(h => !h.revoked_at && reportsOf(h).some(r => r.agent === agent && r.enabled))
}

/** The hosts where `agent` is ready, launchable and not known to be
 *  signed out: the agent page shows its settings only when there is one
 *  (a host still at the sign-in step shows only the hosts). */
export function hostsReady(hosts: readonly HostItem[] | null, agent: string): HostItem[] {
  return (hosts ?? []).filter(h => !h.revoked_at && reportsOf(h).some(r => r.agent === agent && launchable(r) && r.auth !== 'missing'))
}

/** The agents to offer on `host` (redesign 2026-12 §9.1): those its report
 *  says are on and ready, with their sign-in as the host saw it, plus a
 *  name typed by hand ("Other…"). */
export function agentsOf(host: Pick<HostItem, 'agents' | 'mcp_delivery'> | undefined): HostAgentChoices {
  return {
    agents: reportsOf(host).filter(launchable).map(r => ({
      agent: r.agent,
      available: true,
      auth: r.auth,
      cli: r.own_cli ? 'override' : host?.agents ? 'bundled' : 'given',
      ...(r.version ? { adapter_version: r.version } : {}),
      ...(r.auth === 'missing' ? { note: `Not signed in on this host: run \`hennery host login ${r.agent}\` there.` } : {}),
    })),
    other: true,
  }
}

/** Images are hidden only for an agent known to take none
 *  (`images === false`); an agent not probed may take them. */
export function takesImages(agent: Pick<AgentInfo, 'images'>): boolean {
  return agent.images !== false
}

/** An agent as the picker shows it. */
export interface AgentOption {
  agent: string
  label: string
  /** Why it cannot be picked; absent when it can. */
  disabled?: string
}

/** The picker's rules: only `available` agents are listed; auth `missing`
 *  is listed but disabled, with its note; `ok` and `unknown` may be
 *  picked. */
export function agentOptions(agents: AgentInfo[]): AgentOption[] {
  return agents
    .filter((a) => a.available)
    .map((a) => ({
      agent: a.agent,
      label: agentLabel(a.agent),
      ...(a.auth === 'missing' ? { disabled: a.note || 'Not signed in on this host.' } : {}),
    }))
}

/** The other agents a host can start, for "Use <agent> instead" on a
 *  session that failed (redesign 2026-12 `SessionFailed`): the agents the
 *  host reports on and ready (`reportsOf`), without the session's own; two
 *  at most. */
export function otherAgentsOf(host: Pick<HostItem, 'agents' | 'mcp_delivery'> | undefined, current: string): string[] {
  return agentsRunning(host).filter(agent => agent !== current).slice(0, 2)
}
