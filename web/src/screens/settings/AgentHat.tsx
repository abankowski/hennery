// What is different in one hat for an agent (redesign 2026-12 §9,
// `AgentHat`, `AgentCodex`): a row per setting with "Set here" on the hat's
// own values, a warning under a risky mode, a note where a host no longer
// offers a saved value; then what a new session gets on each host.
import { useState } from 'react'
import { putSessionDefaults } from '../../api/defaults'
import { ApiFailure, messageOf, StepUpCancelled } from '../../api/errors'
import { updateHat } from '../../api/manage'
import { useClient } from '../../app-client'
import { Button } from '../../components/ui'
import type { ConfigValue, HatItem, HatSessionDefaults, McpSourcePolicy, OwnerSessionDefaults, SessionConfig } from '../../generated/protocol'
import { agentLabel } from '../../lib/agent'
import { cellLabel, fromSelect, inheritedLabel, MCP_CHOICES, MCP_KEY, mcpName, mcpOf, mcpSupported, notOfferedOn, readable, riskWarnings, rowWords, selectValue, sessionGets, settingRows, strictKey, type HostReading, type SettingRow } from '../../lib/agentSettings'
import { flatConfig, sparseConfig } from '../../lib/defaults'
import { Text, visible } from '../../lib/text'
import { TableSection } from './Agent'
import { Callout, Group, Outcome, Row } from './shared'

const names = (hosts: { name: string }[]) => hosts.map(h => visible(h.name)).join(', ')

export default function AgentHat({ agent, hat, readings, record, shared, onSaved, onHatSaved, onReload }: {
  agent: string; hat: HatItem; readings: HostReading[]; record: HatSessionDefaults; shared: OwnerSessionDefaults | null
  onSaved: (record: HatSessionDefaults) => void; onHatSaved: (hat: HatItem) => void; onReload: () => Promise<HatSessionDefaults>
}) {
  const client = useClient(), name = agentLabel(agent), hatName = visible(hat.name)
  const all = shared?.config ?? {}
  // The record edited is the one mounted with: a later one is not rebased under the edits.
  const [base, setBase] = useState(record)
  const [edits, setEdits] = useState<Record<string, ConfigValue>>(() => flatConfig(record.config))
  // `undefined`: the hat's MCP setting for this agent is not being changed.
  const [mcp, setMcp] = useState<McpSourcePolicy | null | undefined>(undefined)
  const [busy, setBusy] = useState(false), [conflict, setConflict] = useState(false)
  const [error, setError] = useState<string | null>(null), [notice, setNotice] = useState<string | null>(null)
  const current = mcpOf(hat, agent)
  const mcpValue: McpSourcePolicy | '' = mcp === undefined ? (current.own ? current.policy : '') : mcp ?? ''
  const config = sparseConfig(edits)
  const dirty = JSON.stringify(config) !== JSON.stringify(sparseConfig(flatConfig(base.config))) || mcp !== undefined
  const rows = settingRows(agent, readings, { ...flatConfig(base.config), ...edits })
  const off = busy || hat.purging
  const supported = mcpSupported(readings, agent)
  const set = (key: string, value: ConfigValue | undefined) => { setEdits(old => { const next = { ...old }; if (value === undefined) delete next[key]; else next[key] = value; return next }); setNotice(null) }
  const save = async () => {
    setBusy(true); setError(null); setNotice(null)
    try {
      if (JSON.stringify(config) !== JSON.stringify(base.config)) {
        const saved = await putSessionDefaults(client, hat.id, agent, { revision: base.revision, config })
        setBase(saved); setEdits(flatConfig(saved.config)); onSaved(saved)
      }
      if (mcp !== undefined) { onHatSaved(await updateHat(client, hat.id, { mcp_source_overrides: { [agent]: mcp } })); setMcp(undefined) }
      setNotice(`Saved. New ${name} sessions in ${hatName} get it.`)
    } catch (err) {
      if (err instanceof ApiFailure && err.code === 'defaults_changed') setConflict(true)
      else setError(err instanceof StepUpCancelled ? 'Change cancelled. The saved values are unchanged.' : `Could not save. ${messageOf(err)}`)
    } finally { setBusy(false) }
  }
  // After a conflict: the record as it is now becomes the base, so the next
  // save carries its revision. What was changed here stays changed; what
  // was not shows the saved value.
  const reload = async () => {
    setBusy(true); setError(null)
    try {
      const fresh = await onReload()
      const was = flatConfig(base.config), now = flatConfig(fresh.config)
      setEdits(old => {
        const next = { ...now }
        for (const key of new Set([...Object.keys(old), ...Object.keys(was)])) {
          if (JSON.stringify(old[key]) === JSON.stringify(was[key])) continue
          if (key in old) next[key] = old[key]; else delete next[key]
        }
        return next
      })
      setBase(fresh); setConflict(false)
      setNotice('Read again. Your changes are kept over the values saved elsewhere.')
    } catch (err) { setError(`Could not read the saved values. ${messageOf(err)}`) } finally { setBusy(false) }
  }
  const nothingOwn = Object.keys(edits).length === 0 && mcpValue === ''
  return <>
    <Group title={`${name} in ${hatName}`} hint="Leave a value as it is to keep what all hats get." label={`${name} in ${hatName}`}
      foot={<>
        <Button variant="ghost" className="ag-clear" disabled={off || nothingOwn} onClick={() => { setEdits({}); setMcp(current.own ? null : undefined); setNotice(null) }}>Clear own values</Button>
        <Button variant="ghost" disabled={off || !dirty} onClick={() => { setEdits(flatConfig(base.config)); setMcp(undefined); setConflict(false); setError(null) }}>Cancel</Button>
        <Button variant="primary" disabled={off || !dirty || conflict} onClick={() => void save()}>{busy ? 'Saving…' : 'Save'}</Button>
      </>}>
      {hat.purging && <div className="ui-row"><Outcome error="This hat is being deleted. Its settings are read-only." /></div>}
      {rows.map(row => <SettingRowView key={row.key} agent={agent} scope={hatName} row={row} readings={readings} shared={all} value={edits[row.key]} disabled={off} onChange={value => set(row.key, value)} />)}
      <Row className="ag-row" title={<>{rowWords(agent, MCP_KEY).title}{mcpValue !== '' && <span className="ui-label">Set here</span>}</>} hint={<>{rowWords(agent, MCP_KEY).hint}{mcpValue !== '' && <> Without this: {mcpName(hat.mcp_source_policy)}, from the hat.</>}</>}>
        <select className="ui-select" aria-label={rowWords(agent, MCP_KEY).title} value={mcpValue} disabled={off} onChange={e => { setMcp(e.target.value === '' ? (current.own ? null : undefined) : e.target.value as McpSourcePolicy); setNotice(null) }}>
          <option value="">{mcpName(hat.mcp_source_policy)} (from the hat)</option>
          {MCP_CHOICES.map(c => <option key={c.value} value={c.value} disabled={c.value !== 'legacy' && c.value !== mcpValue && !supported.includes(c.value)}>{c.name}</option>)}
        </select>
      </Row>
      {mcpValue !== '' && mcpValue !== 'legacy' && !supported.includes(mcpValue) && <div className="ag-note"><Callout kind="warn" role="status">No paired host reports support for this. Starting is refused on a host without it.</Callout></div>}
      {conflict && <div className="ui-row"><p className="sp-outcome form-error" role="alert">These values changed elsewhere. Your edits are kept. <Button small variant="ghost" disabled={busy} onClick={() => void reload()}>Reload and review</Button></p></div>}
      {(error || notice) && <div className="ui-row"><Outcome error={error} notice={notice} /></div>}
    </Group>
    <SessionGets agent={agent} readings={readings} config={config} shared={all} mcp={mcpValue === '' ? mcpOf({ ...hat, mcp_source_overrides: { ...hat.mcp_source_overrides, [agent]: { policy: null, revision: 0 } } }, agent).policy : mcpValue} />
  </>
}

/** One setting of a hat, or of all hats (`scope` names which): the value
 *  set here, or what it would get without one. */
export function SettingRowView({ agent, scope, row, readings, shared = {}, value, disabled, onChange }: { agent: string; scope: string; row: SettingRow; readings: HostReading[]; shared?: SessionConfig; value: ConfigValue | undefined; disabled: boolean; onChange: (value: ConfigValue | undefined) => void }) {
  const inherited = inheritedLabel(row, readings, shared)
  const own = value !== undefined
  const unknown = own && row.kind === 'select' && row.key !== 'protocol' && !row.choices.some(c => c.value === value)
  const missing = own ? notOfferedOn(readings, row.key, value) : []
  const warnings = own ? riskWarnings(agent, scope, readings, sparseConfig({ [row.key]: value })) : []
  return <>
    <Row className="ag-row" title={<>{row.title}{own && <span className="ui-label">Set here</span>}</>} hint={<>
      {row.hint}{own && <> Without this: {inherited.replace(/ \((.+)\)$/, ', $1')}.</>}
      {missing.length > 0 && <span className="ag-bad"><br />Not offered on <Text>{names(missing)}</Text> any more. {strictKey(readings, row.key) ? 'Sessions there must confirm it before the first prompt.' : `New sessions there use the host’s ${row.title.toLowerCase()}.`} Pick another one.</span>}
    </>}>
      <select className="ui-select" aria-label={row.title} value={selectValue(value)} disabled={disabled} onChange={e => onChange(fromSelect(row, e.target.value))}>
        <option value="">{inherited}</option>
        {row.kind === 'boolean' ? <><option value="true">On</option><option value="false">Off</option></> : row.choices.map(c => <option key={c.value} value={c.value}>{c.name}</option>)}
        {unknown && <option value={String(value)}>{String(value)} (not offered)</option>}
      </select>
    </Row>
    {warnings.map(w => <div key={w} className="ag-note"><Callout kind="warn">{w}</Callout></div>)}
  </>
}

/** What a new session of the hat gets on each readable host: its values
 *  over those for all hats over the host's. */
export function SessionGets({ agent, readings, config, shared = {}, mcp }: { agent: string; readings: HostReading[]; config: ReturnType<typeof sparseConfig>; shared?: SessionConfig; mcp: McpSourcePolicy }) {
  const hosts = readable(readings)
  const combined = { ...flatConfig(shared), ...flatConfig(config) }
  const rows = settingRows(agent, readings, combined)
  const strict = (key: string) => strictKey(readings, key)
  return <TableSection title="What a new session gets" hint="Everything combined, for a session in the home folder. A project can change what the host offers." label="Result per host">
    <thead><tr><th scope="col">Host</th>{rows.map(row => <th key={row.key} scope="col">{row.title}</th>)}<th scope="col">{rowWords(agent, MCP_KEY).title}</th></tr></thead>
    <tbody>{hosts.map(reading => {
      const gets = sessionGets(reading, config, shared)
      const supported = reading.host.mcp_source_policies?.[agent]?.includes(mcp) ?? false
      return <tr key={reading.host.host_id}><th scope="row"><Text>{reading.host.name}</Text></th>
        {rows.map(row => <td key={row.key}>{gets.missing.includes(row.key) ? <>{strict(row.key) ? cellLabel(reading, row.key, combined[row.key]) : <>Host’s {row.title.toLowerCase()}</>}<span className={`ui-status ui-status-${strict(row.key) ? 'warn' : 'wait'}`}>{strict(row.key) ? 'Must be confirmed' : 'Saved value missing'}</span></> : cellLabel(reading, row.key, gets.values[row.key])}</td>)}
        <td>{mcpName(mcp)}{mcp !== 'legacy' && !supported && <span className="ui-status ui-status-fail">Not supported</span>}</td>
      </tr>
    })}{hosts.length === 0 && <tr><td colSpan={rows.length + 2} className="ag-dim">No host is online to read.</td></tr>}</tbody>
  </TableSection>
}
