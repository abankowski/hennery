// An agent's page in Settings (redesign 2026-12 §9, `AgentAll`, `AgentHat`,
// `AgentCompare`, `AgentLocked`, `AgentPhone`): what a new session of it
// starts with. Tabs for all hats, each hat and a comparison; a chain that
// says what wins; what every host uses on its own, read in its home folder.
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { allHatsDefaults, sessionDefaults } from '../../api/defaults'
import { runtimeCatalog } from '../../api/delegation'
import { ApiFailure, messageOf } from '../../api/errors'
import { hats as listHats, hosts as listHosts } from '../../api/manage'
import { useClient } from '../../app-client'
import { Button, Icon } from '../../components/ui'
import type { HatItem, HatSessionDefaults, HostItem, HostProjects, OwnerSessionDefaults } from '../../generated/protocol'
import { useMediaQuery } from '../../hooks/useMediaQuery'
import { useResource } from '../../hooks/useResource'
import { agentLabel } from '../../lib/agent'
import { hostsReady } from '../../lib/agents'
import { useSessionScope } from '../../components/SessionScope'
import { allCount, cellLabel, choiceName, hostValue, lastRead, MCP_KEY, mcpName, mcpOf, ownCount, PROTOCOL_KEY, readable, rowWords, settingRows, type HostReading } from '../../lib/agentSettings'
import { flatConfig } from '../../lib/defaults'
import { safeColour } from '../../lib/manage'
import { Text, visible } from '../../lib/text'
import { Link, navigate, useLocation } from '../../router'
import AgentAll from './AgentAll'
import AgentHat from './AgentHat'
import AgentHosts from './AgentHosts'
import { HatDot, Outcome, SettingsPage } from './shared'
import '../../styles/agents.css'

const DESKTOP = '(min-width: 768px)'

/** A hat's saved values for the agent; a hat without any has an empty record. */
async function recordOf(client: ReturnType<typeof useClient>, hat: HatItem, agent: string): Promise<HatSessionDefaults> {
  try { return await sessionDefaults(client, hat.id, agent) }
  catch (err) { if (err instanceof ApiFailure && err.status === 404) return { hat_id: hat.id, agent, revision: 0, config: {} }; throw err }
}

/** The owner's values for all hats of the agent; a collector without the
 *  route (an older one, a gateway) gives an empty record. */
async function allRecordOf(client: ReturnType<typeof useClient>, agent: string): Promise<OwnerSessionDefaults> {
  try { return await allHatsDefaults(client, agent) }
  catch (err) { if (err instanceof ApiFailure && err.status === 404) return { agent, revision: 0, config: {} }; throw err }
}

/** What turning the agent on does, under the Hosts section while it is
 *  on no host (redesign 2026-12 §9.1, `GrokOff`). */
const LEAD: Record<string, string> = { grok: 'The coding agent from xAI. Turn it on for each host where you want to use it.' }

export default function AgentPage({ agent }: { agent: string }) {
  const client = useClient(), { search } = useLocation()
  const scope = useSessionScope()
  const query = new URLSearchParams(search)
  const name = agentLabel(agent)
  const hats = useResource(() => listHats(client), [client])
  const hosts = useResource(() => listHosts(client), [client])
  const replaceHost = (host: HostItem) => hosts.set(all => (all ?? []).map(h => h.host_id === host.host_id ? host : h))
  const reloadHosts = hosts.reload
  const [hatList, setHatList] = useState<HatItem[] | null>(null)
  useEffect(() => { if (hats.data) setHatList(hats.data) }, [hats.data])
  const live = useMemo(() => (hosts.data ?? []).filter(h => !h.revoked_at), [hosts.data])
  const records = useResource(async () => {
    const out: Record<string, HatSessionDefaults> = {}
    await Promise.all((hats.data ?? []).map(async hat => { out[hat.id] = await recordOf(client, hat, agent) }))
    return out
  }, [client, agent, hats.data])
  const all = useResource(() => allRecordOf(client, agent), [client, agent])
  // Each live host, read in its home folder; an offline host stays unread.
  const [readings, setReadings] = useState<Record<string, HostReading>>({})
  const [reading, setReading] = useState(false)
  const generation = useRef(0), homes = useRef<Record<string, string>>({})
  const read = useCallback(async (again: boolean) => {
    const current = ++generation.current
    setReading(true)
    const put = (reading: HostReading) => { if (current === generation.current) setReadings(all => ({ ...all, [reading.host.host_id]: reading })) }
    await Promise.all(live.map(async host => {
      if (!host.connected) { put({ host, catalog: null }); return }
      try {
        const home = homes.current[host.host_id] ?? ((await client.request<HostProjects>('GET', `/api/hosts/${encodeURIComponent(host.host_id)}/projects`).then(p => p.home, () => '')) || host.workspace_roots[0] || '/')
        homes.current[host.host_id] = home
        // Nothing saved for the home folder yet: read the host now, once.
        let catalog = await runtimeCatalog(client, host.host_id, agent, home, undefined, again)
        if (!again && catalog.freshness === 'unknown') catalog = await runtimeCatalog(client, host.host_id, agent, home, undefined, true)
        put({ host, catalog })
      } catch (err) { put({ host, catalog: null, error: messageOf(err) }) }
    }))
    if (current === generation.current) setReading(false)
  }, [client, live, agent])
  useEffect(() => { void read(false) }, [read])
  const list = useMemo(() => live.map(host => readings[host.host_id] ?? { host, catalog: null }), [live, readings])
  const pending = live.some(host => host.connected && !readings[host.host_id])

  const compare = query.get('tab') === 'compare', hostsTab = query.get('tab') === 'hosts'
  const hat = !compare && !hostsTab && query.get('hat') ? hatList?.find(h => h.id === query.get('hat')) : undefined
  // On no host yet: only the Hosts section, with what happens next (redesign 2026-12 §9.1).
  const nowhere = hosts.data !== null && hostsReady(hosts.data, agent).length === 0
  const tab: 'all' | 'compare' | 'hat' | 'hosts' = nowhere || hostsTab ? 'hosts' : compare ? 'compare' : hat ? 'hat' : 'all'
  const base = `/settings/agents/${encodeURIComponent(agent)}`
  // Turned on from that page: the Hosts tab stays open as the host becomes
  // ready, rather than the settings taking its place mid-download.
  const wasNowhere = useRef(false)
  useEffect(() => {
    if (nowhere) wasNowhere.current = true
    else if (wasNowhere.current && !hostsTab) { wasNowhere.current = false; navigate(`${base}?tab=hosts`, { replace: true }) }
  }, [nowhere, hostsTab, base])
  const desktop = useMediaQuery(DESKTOP)
  const error = hats.error ?? hosts.error ?? records.error ?? all.error
  const loading = !hatList || !hosts.data || !records.data || !all.data
  const hatRecord = hat && records.data ? records.data[hat.id] : undefined
  const onSaved = (saved: HatSessionDefaults) => records.set(every => every ? { ...every, [saved.hat_id]: saved } : every)
  const onAllSaved = (saved: OwnerSessionDefaults) => all.set(() => saved)
  const onHatSaved = (saved: HatItem) => setHatList(all => all ? all.map(h => h.id === saved.id ? saved : h) : all)

  const tabs = <>
    <Link to={base} className="ui-tab" aria-current={tab === 'all' ? 'page' : undefined}>All hats{allCount(all.data) > 0 && <> <span className="ui-count" aria-label={`${allCount(all.data)} ${allCount(all.data) === 1 ? 'value' : 'values'} for all hats`}>{allCount(all.data)}</span></>}</Link>
    {(hatList ?? []).map(h => {
      const n = ownCount(records.data?.[h.id], h, agent)
      return <Link key={h.id} to={`${base}?hat=${encodeURIComponent(h.id)}`} className="ui-tab" aria-current={tab === 'hat' && hat?.id === h.id ? 'page' : undefined}><HatDot colour={safeColour(h.colour)} /><Text>{h.name}</Text>{n > 0 && <> <span className="ui-count" aria-label={`${n} own ${n === 1 ? 'value' : 'values'}`}>{n}</span></>}</Link>
    })}
    <Link to={`${base}?tab=compare`} className="ui-tab" aria-current={tab === 'compare' ? 'page' : undefined}>Compare</Link>
    <Link to={`${base}?tab=hosts`} className="ui-tab" aria-current={tab === 'hosts' ? 'page' : undefined}>Hosts</Link>
  </>
  const picker = <div className="field ag-pick"><label className="field-label" htmlFor="ag-settings-for">Settings for</label>
    <select id="ag-settings-for" className="ui-select" value={tab === 'all' ? '' : tab === 'compare' || tab === 'hosts' ? tab : hat!.id} onChange={e => navigate(e.target.value === '' ? base : e.target.value === 'compare' || e.target.value === 'hosts' ? `${base}?tab=${e.target.value}` : `${base}?hat=${encodeURIComponent(e.target.value)}`)}>
      <option value="">All hats</option>{(hatList ?? []).map(h => <option key={h.id} value={h.id}>{visible(h.name)}</option>)}<option value="compare">Compare</option><option value="hosts">Hosts</option>
    </select></div>
  const readAgain = <Button variant="secondary" disabled={reading || !live.some(h => h.connected)} onClick={() => void read(true)}><Icon name="arrow-path" size={16} />{reading ? 'Reading…' : 'Read hosts again'}</Button>
  const hostsSection = <AgentHosts agent={agent} hosts={live} sessions={scope?.list.shown ?? []} onChanged={replaceHost} onReload={reloadHosts} />
  if (nowhere) {
    return <SettingsPage title={name} lead={LEAD[agent] ?? `${name} is on no host yet. Turn it on for each host where you want to use it.`} className="ag">
      {error && <Outcome error={error} />}
      {hostsSection}
      <section className="sp-sec" aria-label="What happens when you turn it on">
        <div className="ui-group-head"><h2>What happens when you turn it on</h2></div>
        <ol className="howto">
          <li>The host downloads {name} and checks the file. Running sessions are not interrupted.</li>
          <li>You sign in once in a terminal on that host, with your own {name} account.</li>
          <li>{name} appears in New session for that host, and its settings appear on this page.</li>
        </ol>
      </section>
    </SettingsPage>
  }
  return <SettingsPage title={name} lead={tab === 'hosts' ? `What a new ${name} session starts with, and the hosts it runs on.` : `What a new ${name} session starts with. Set it once for all hats, then change only what is different in a hat.`} className="ag"
    action={<>{query.get('return') === 'new' && <Link to="/new?restore=1" className="btn btn-ghost">Back to new session</Link>}{tab !== 'hosts' && readAgain}</>}>
    {desktop ? <nav className="ui-tabs ag-tabs" aria-label="Where these settings apply">{tabs}</nav> : picker}
    {error && <Outcome error={error} />}
    {tab === 'hosts' && hostsSection}
    {tab !== 'compare' && tab !== 'hosts' && <section className="ag-order" aria-label="Order of settings">
      <ol className="ladder">{[['Host', false], ['All hats', tab === 'all'], [tab === 'hat' ? visible(hat!.name) : 'Each hat', tab === 'hat'], ['Session', false]].map(([step, on], i, all) => <li key={String(step)} className={on ? 'on' : undefined} aria-current={on ? 'step' : undefined}><span>{step}</span>{i < all.length - 1 && <Icon name="chevron-right" size={14} />}</li>)}</ol>
      <p>{tab === 'all' ? 'You are setting the starting point for every hat. Whatever is set further right wins.' : `You are setting what is different in ${visible(hat!.name)}. Whatever is set further right wins.`}</p>
    </section>}
    {tab === 'all' && <>
      {all.data ? <AgentAll key={`all:${agent}`} agent={agent} readings={list} record={all.data} onSaved={onAllSaved} onReload={async () => { const fresh = await allRecordOf(client, agent); onAllSaved(fresh); return fresh }} /> : !error && <p role="status">Loading…</p>}
      <HostsTable agent={agent} readings={list} pending={pending} />
    </>}
    {tab === 'hat' && hat && (hatRecord && all.data ? <AgentHat key={`${hat.id}:${agent}`} agent={agent} hat={hat} readings={list} record={hatRecord} shared={all.data} onSaved={onSaved} onHatSaved={onHatSaved} onReload={async () => { const fresh = await recordOf(client, hat, agent); onSaved(fresh); return fresh }} /> : !error && <p role="status">Loading…</p>)}
    {tab === 'compare' && (loading ? !error && <p role="status">Loading…</p> : <CompareTable agent={agent} hats={hatList ?? []} records={records.data ?? {}} shared={all.data ?? null} readings={list} />)}
  </SettingsPage>
}

export function TableSection({ title, hint, label, children, min = 620 }: { title: string; hint?: ReactNode; label: string; children: ReactNode; min?: number }) {
  return <section className="sp-sec" aria-label={title}>
    <div className="ui-group-head"><h2>{title}</h2>{hint && <p>{hint}</p>}</div>
    <div className="ag-table-wrap"><table className="tbl" aria-label={label} style={{ minWidth: min }}>{children}</table></div>
  </section>
}

/** What hosts use on their own: each live host's values in its home folder. */
function HostsTable({ agent, readings, pending }: { agent: string; readings: HostReading[]; pending: boolean }) {
  const rows = settingRows(agent, readings).filter(row => row.key !== PROTOCOL_KEY)
  const now = Date.now()
  return <TableSection title="What hosts use on their own" hint={<>Set in the agent setup on each host, read in the home folder. Used where you leave “Same as the host”.</>} label="What each host uses">
    <thead><tr><th scope="col">Host</th>{rows.map(row => <th key={row.key} scope="col">{row.title}</th>)}<th scope="col">Last read</th></tr></thead>
    <tbody>{readings.map(reading => <tr key={reading.host.host_id} className={reading.host.connected ? undefined : 'ag-dim'}>
      <th scope="row"><Text>{reading.host.name}</Text></th>
      {rows.map(row => <td key={row.key}>{reading.catalog ? cellLabel(reading, row.key, hostValue(reading, row.key)) : '—'}</td>)}
      <td className="ag-dim">{reading.host.connected && !reading.catalog && !reading.error && pending ? 'Reading…' : lastRead(reading, now)}</td>
    </tr>)}{readings.length === 0 && <tr><td colSpan={rows.length + 2} className="ag-dim">No host is paired yet.</td></tr>}</tbody>
  </TableSection>
}

/** Every value side by side: the hosts, all hats, each hat. */
function CompareTable({ agent, hats, records, shared, readings }: { agent: string; hats: HatItem[]; records: Record<string, HatSessionDefaults>; shared: OwnerSessionDefaults | null; readings: HostReading[] }) {
  const hostCols = readable(readings)
  const all = flatConfig(shared?.config ?? {})
  const saved = Object.assign({}, all, ...hats.map(h => flatConfig(records[h.id]?.config ?? {})))
  const rows = settingRows(agent, readings, saved)
  const base = `/settings/agents/${encodeURIComponent(agent)}`
  const own = (value: ReactNode) => <strong>{value}</strong>
  const dim = (value: ReactNode) => <span className="ag-dim">{value}</span>
  return <TableSection title="Every value side by side" hint="Each hat shows what it really uses. Bold is set in that column, grey comes from further left." label="All settings, all hats" min={720}>
    <thead><tr><th scope="col">Setting</th>{hostCols.map(r => <th key={r.host.host_id} scope="col"><Text>{r.host.name}</Text></th>)}<th scope="col">All hats</th>{hats.map(h => <th key={h.id} scope="col"><Link to={`${base}?hat=${encodeURIComponent(h.id)}`} className="ag-hat"><HatDot colour={safeColour(h.colour)} /><Text>{h.name}</Text></Link></th>)}</tr></thead>
    <tbody>
      {rows.map(row => {
        const hostNames = [...new Set(hostCols.map(r => hostValue(r, row.key)).filter(v => v !== undefined).map(v => choiceName(row, v)))]
        const fromHosts = hostNames.length === 1 ? hostNames[0] : hostNames.length === 0 ? 'Same as the host' : 'Per host'
        const inherited = all[row.key] === undefined ? fromHosts : choiceName(row, all[row.key]) || String(all[row.key])
        return <tr key={row.key}><th scope="row">{row.title}</th>
          {hostCols.map(r => <td key={r.host.host_id}>{cellLabel(r, row.key, hostValue(r, row.key))}</td>)}
          <td>{all[row.key] === undefined ? dim(fromHosts) : own(inherited)}</td>
          {hats.map(h => { const value = flatConfig(records[h.id]?.config ?? {})[row.key]; return <td key={h.id}>{value === undefined ? dim(inherited) : own(choiceName(row, value) || String(value))}</td> })}
        </tr>
      })}
      <tr><th scope="row">{rowWords(agent, MCP_KEY).title}</th>{hostCols.map(r => <td key={r.host.host_id}>{dim('Per hat')}</td>)}<td>{dim('—')}</td>{hats.map(h => { const m = mcpOf(h, agent); return <td key={h.id}>{m.own ? own(mcpName(m.policy)) : dim(mcpName(m.policy))}</td> })}</tr>
    </tbody>
  </TableSection>
}
