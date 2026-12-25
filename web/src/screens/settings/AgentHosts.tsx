// An agent's hosts (redesign 2026-12 §9.1, `GrokOff`, `GrokSetup`,
// `GrokFail`, `GrokPhone`, `CodexOff`): one row per host with where the
// agent stands there and a switch. Turning it on asks the host to download
// and check the program; turning it off is confirmed when sessions use the
// agent on that host. Sign-in is always in a terminal on the host: the row
// shows the command, and "Check again" asks the host whether it is signed
// in. Nothing here ever carries a path, a version, a URL or a checksum to
// the host: only the agent's name and the switch.
import { useCallback, useEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { runtimeCatalog } from '../../api/delegation'
import { ApiFailure, messageOf, StepUpCancelled } from '../../api/errors'
import { setHostAgent } from '../../api/manage'
import { useClient } from '../../app-client'
import ConfirmDialog from '../../components/ConfirmDialog'
import { Button, Icon, type IconName } from '../../components/ui'
import type { AgentReport, HostItem, HostProjects } from '../../generated/protocol'
import type { SessionSummary } from '../../generated/view'
import { agentLabel } from '../../lib/agent'
import { reportsOf } from '../../lib/agents'
import { platformLabel, whenLabel } from '../../lib/manage'
import { Text, visible } from '../../lib/text'
import { Callout } from './shared'

/** How often the hosts are read again while a download runs. */
const DOWNLOAD_POLL_MS = 1500
/** Reads after a download landed, for the host's own sign-in check. */
const SETTLE_POLLS = 8

/** Where the agent stands on one host, as the row shows it. */
type RowState =
  | { kind: 'offline' }
  | { kind: 'old' }
  | { kind: 'fixed'; report: AgentReport | undefined }
  | { kind: 'off' }
  | { kind: 'downloading'; report: AgentReport }
  | { kind: 'waiting' }
  | { kind: 'failed'; report: AgentReport }
  | { kind: 'sign-in'; report: AgentReport }
  | { kind: 'ready'; report: AgentReport }

export function rowState(host: HostItem, agent: string): RowState {
  const report = host.agents?.find(r => r.agent === agent)
  if (!host.connected) return { kind: 'offline' }
  if (host.agents_fixed) return { kind: 'fixed', report }
  if (!host.capabilities.includes('agent_switch')) return { kind: 'old' }
  // Can switch, but has not reported yet: its first connection since the
  // update, the collector is asking it.
  if (!host.agents) return { kind: 'waiting' }
  // A first download runs before the switch is recorded: the host reports
  // it as downloading with the switch it will land with.
  if (report?.state === 'downloading') return { kind: 'downloading', report }
  if (report?.state === 'failed' && (report.note || report.launchable)) return { kind: 'failed', report }
  if (!report || !report.enabled) return { kind: 'off' }
  if (report.auth === 'missing') return { kind: 'sign-in', report }
  return { kind: 'ready', report }
}

const MB = 1024 * 1024
const mb = (bytes: number) => `${Math.max(1, Math.round(bytes / MB))} MB`

/** The pinned version and download size, from any host that reports them. */
function pinned(hosts: HostItem[], agent: string): { version?: string; size?: number } {
  const reports = hosts.flatMap(h => h.agents ?? []).filter(r => r.agent === agent)
  return { version: reports.find(r => r.version)?.version, size: reports.find(r => r.download_size)?.download_size }
}

function statusChip(tone: string, icon: IconName, label: string) {
  return <span className={`ui-status ui-status-${tone}`}><Icon name={icon} size={12} />{label}</span>
}

export default function AgentHosts({ agent, hosts, sessions, onChanged, onReload }: {
  agent: string
  /** Every host but the revoked ones. */
  hosts: HostItem[]
  /** The sessions in view, for how many use the agent on a host. */
  sessions: SessionSummary[]
  onChanged: (host: HostItem) => void
  onReload: () => void
}) {
  const client = useClient(), name = agentLabel(agent)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [turnOff, setTurnOff] = useState<{ host: HostItem; using: number; back: () => HTMLElement | null } | null>(null)
  const pin = pinned(hosts, agent)
  const program = hosts.some(h => (h.agents ?? []).some(r => r.agent === agent && (r.download_size !== undefined || r.state === 'downloading')))
  const downloading = hosts.some(h => rowState(h, agent).kind === 'downloading')
  // While a host downloads, the list is read again until it is done, and a
  // few times more after: the host checks the sign-in once the program
  // landed, and that answer comes a moment later.
  const tail = useRef(0)
  useEffect(() => {
    if (downloading) tail.current = SETTLE_POLLS
    else if (tail.current === 0) return
    const t = setInterval(() => {
      if (!downloading && --tail.current <= 0) clearInterval(t)
      onReload()
    }, DOWNLOAD_POLL_MS)
    return () => clearInterval(t)
  }, [downloading, onReload])

  const switchTo = async (host: HostItem, enabled: boolean) => {
    setBusy(host.host_id); setError(null)
    try { onChanged(await setHostAgent(client, host.host_id, agent, enabled)) }
    catch (err) {
      if (err instanceof StepUpCancelled) return
      setError(err instanceof ApiFailure && err.code === 'host_needs_update' ? `${visible(host.name)} runs an older Hennery: update it there first.` : `Could not change ${name} on ${visible(host.name)}. ${messageOf(err)}`)
    } finally { setBusy(null) }
  }
  const using = (host: HostItem) => sessions.filter(s => s.host_id === host.host_id && s.agent === agent && s.lifecycle === 'active').length
  const onSwitch = (host: HostItem, on: boolean, back: () => HTMLElement | null) => {
    if (on) { void switchTo(host, true); return }
    const n = using(host)
    if (n > 0) setTurnOff({ host, using: n, back })
    else void switchTo(host, false)
  }

  const hint = program
    ? <>Turning it on downloads version {pin.version ? <Text>{pin.version}</Text> : 'pinned by Hennery'}{pin.size ? `, about ${mb(pin.size)}` : ''}. Later versions come with Hennery updates.</>
    : <>{name} comes with Hennery on every host. Turning it off keeps new sessions from using it there.</>
  return <>
    <section className="sp-sec" aria-label="Hosts">
      <div className="ui-group-head"><h2>Hosts</h2><p>{hint}</p></div>
      {error && <Callout kind="fail" role="alert"><Text>{error}</Text></Callout>}
      {hosts.length === 0 && <p className="sp-empty">No host is paired yet.</p>}
      {hosts.length > 0 && <ul className="aghs" aria-label={`${name} on each host`}>
        {hosts.map(host => <HostRow key={host.host_id} agent={agent} host={host} busy={busy === host.host_id} using={using(host)} onSwitch={(on, back) => onSwitch(host, on, back)} onChecked={onReload} />)}
      </ul>}
    </section>
    {turnOff && <ConfirmDialog
      title={`Turn off ${name} on ${visible(turnOff.host.name)}?`}
      confirm="Turn off"
      danger
      action={() => switchTo(turnOff.host, false)}
      onClose={() => setTurnOff(null)}
      returnFocus={turnOff.back}
    >
      <p>New sessions on <Text>{turnOff.host.name}</Text> cannot use {name}.</p>
      <p>{turnOff.using === 1 ? '1 session is' : `${turnOff.using} sessions are`} using it now. {turnOff.using === 1 ? 'It keeps' : 'They keep'} running. Once {turnOff.using === 1 ? 'it parks' : 'they park'}, you can resume {turnOff.using === 1 ? 'it' : 'them'} only after you turn {name} on again.</p>
      <p className="ns-note"><Icon name="information-circle" size={16} /><span>Session history and your {name} sign-in on <Text>{turnOff.host.name}</Text> stay.</span></p>
    </ConfirmDialog>}
  </>
}

function HostRow({ agent, host, busy, using, onSwitch, onChecked }: {
  agent: string; host: HostItem; busy: boolean; using: number
  onSwitch: (on: boolean, back: () => HTMLElement | null) => void
  onChecked: () => void
}) {
  const client = useClient(), name = agentLabel(agent)
  const state = rowState(host, agent)
  const toggle = useRef<HTMLInputElement>(null)
  const [checking, setChecking] = useState(false)
  const [copied, setCopied] = useState(false)
  const home = useRef<string | null>(null)
  const command = `hennery host login ${agent}`
  const hostName = visible(host.name)
  const platform = platformLabel(host.platform)
  // "Check again": the host is asked whether the agent is signed in (a
  // catalog probe in its home folder); only yes, no or unknown comes back.
  const check = useCallback(async () => {
    setChecking(true)
    try {
      const dir = home.current ?? ((await client.request<HostProjects>('GET', `/api/hosts/${encodeURIComponent(host.host_id)}/projects`).then(p => p.home, () => '')) || host.workspace_roots[0] || '/')
      home.current = dir
      await runtimeCatalog(client, host.host_id, agent, dir, undefined, true).catch(() => undefined)
    } finally { setChecking(false); onChecked() }
  }, [client, host.host_id, host.workspace_roots, agent, onChecked])
  const copy = async () => {
    try { await navigator.clipboard.writeText(command); setCopied(true); setTimeout(() => setCopied(false), 1500) } catch { /* the command is on screen */ }
  }
  const on = state.kind === 'sign-in' || state.kind === 'ready' || ((state.kind === 'downloading' || state.kind === 'failed' || state.kind === 'fixed') && state.report?.enabled === true) || (state.kind === 'offline' && reportsOf(host).some(r => r.agent === agent && r.enabled))
  // A version runs while a newer one is downloaded, or failed to be.
  const runs = (state.kind === 'downloading' || state.kind === 'failed') && state.report.launchable
  const disabled = busy || state.kind === 'offline' || state.kind === 'old' || state.kind === 'waiting' || state.kind === 'fixed'
  const seen = host.last_seen_at ? `last seen ${whenLabel(host.last_seen_at)}` : 'never connected'
  let line: ReactNode, chip: ReactNode = null, extra: ReactNode = null
  switch (state.kind) {
    case 'offline':
      line = <>Offline, {seen}. You can {on ? 'change this' : 'turn it on'} when the host is back.</>
      chip = statusChip('idle', 'minus-circle', 'Offline')
      break
    case 'old':
      line = <>Has Hennery <Text>{host.host_version}</Text>. Update Hennery there first, then turn {name} on.</>
      chip = statusChip('warn', 'shield-exclamation', 'Update needed')
      break
    case 'waiting':
      line = <>Asking the host where {name} stands.</>
      chip = statusChip('idle', 'arrow-path', 'Asking')
      break
    case 'fixed':
      line = <>{platform}, online. Started with its own agent commands: {on ? `${name} is on there` : `${name} is not among them`}, and the switch does nothing.</>
      chip = on ? statusChip('run', 'play-circle', 'Ready') : null
      break
    case 'off':
      line = <>{platform}, online</>
      break
    case 'downloading': {
      const p = state.report.progress
      line = !on ? <>Turned off. The download finishes, and {name} stays off.</>
        : runs ? <>Version <Text>{state.report.version ?? '?'}</Text> runs{using > 0 ? ` for ${using === 1 ? '1 session' : `${using} sessions`}` : ''}. Downloading the newer {name} pinned by Hennery.</>
        : <>Downloading {name}{state.report.version ? <> <Text>{state.report.version}</Text></> : ''}</>
      chip = statusChip('start', 'arrow-path', 'Downloading')
      extra = <div className="agh-x"><div className="agh-p">
        <span className="meter" role="progressbar" aria-label="Download" aria-valuemin={0} aria-valuemax={100} aria-valuenow={p && p.total > 0 ? Math.round((p.done / p.total) * 100) : 0} style={{ '--lv': 'var(--hn-accent)' } as CSSProperties}><span style={{ width: `${p && p.total > 0 ? Math.round((p.done / p.total) * 100) : 0}%` }} /></span>
        <span>{p && p.total > 0 ? `${mb(p.done)} of ${mb(p.total)}`.replace(/^1 MB of/, '0 MB of') : 'Starting…'}</span>
      </div></div>
      break
    }
    case 'failed':
      line = runs ? <>Version <Text>{state.report.version ?? '?'}</Text> runs{using > 0 ? ` for ${using === 1 ? '1 session' : `${using} sessions`}` : ''}. The newer {name} pinned by Hennery could not be downloaded.</>
        : state.report.enabled ? <>{name} is on, but cannot start there.</> : <>{name} could not be turned on. Nothing changed on this host.</>
      chip = statusChip('fail', 'exclamation-circle', runs ? 'Update failed' : state.report.enabled ? 'Not working' : 'Download failed')
      extra = <div className="agh-x"><div className="agh-a"><span><Text>{host.name}</Text>: <Text>{state.report.note ?? 'the host did not say why'}</Text></span><Button small disabled={busy} onClick={() => onSwitch(true, () => toggle.current)}><Icon name="arrow-path" size={16} />Try again</Button></div></div>
      break
    case 'sign-in':
      line = <>Downloaded. One step left before you can use it.</>
      chip = statusChip('wait', 'hand-raised', 'Sign in')
      extra = <div className="agh-x">
        <p>Open a terminal on <Text>{host.name}</Text> and run:</p>
        <div className="cmd"><code>{command}</code><Button small aria-label={`Copy the command for ${hostName}`} onClick={() => void copy()}><Icon name="clipboard-document" size={16} />{copied ? 'Copied' : 'Copy'}</Button></div>
        <div className="agh-a"><span>This opens {name}’s own sign-in. Hennery does not see or store your password or token.</span><Button small disabled={checking} onClick={() => void check()}><Icon name="arrow-path" size={16} />{checking ? 'Checking…' : 'Check again'}</Button></div>
      </div>
      break
    case 'ready':
      line = <>{state.report.own_cli ? 'Your own program' : state.report.version ? <>Version <Text>{state.report.version}</Text></> : 'Ready'}, {state.report.auth === 'ok' ? 'signed in' : 'sign-in not checked'}{using > 0 ? `. ${using === 1 ? '1 session is' : `${using} sessions are`} using it.` : '.'}{state.report.auth !== 'ok' && <> <button type="button" className="btn btn-ghost btn-sm agh-check" disabled={checking} onClick={() => void check()}>{checking ? 'Checking…' : 'Check sign-in'}</button></>}</>
      chip = statusChip('run', 'play-circle', 'Ready')
      break
  }
  return <li className="agh" aria-label={hostName}>
    <div className="agh-t"><strong><Text>{host.name}</Text></strong><small>{line}</small></div>
    <div>{chip}</div>
    <input ref={toggle} type="checkbox" role="switch" className="plain-switch" aria-label={`${name} on ${hostName}`} checked={on} disabled={disabled} onChange={e => onSwitch(e.target.checked, () => toggle.current)} />
    {extra}
  </li>
}
