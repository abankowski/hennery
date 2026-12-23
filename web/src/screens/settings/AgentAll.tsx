// What every hat gets for an agent (redesign 2026-12 §9, `AgentAll`): a row
// per setting with "Same as the host" where nothing is set, the owner's
// value for all hats where it is; a hat's own values sit on top of these.
import { useState } from 'react'
import { putAllHatsDefaults } from '../../api/defaults'
import { ApiFailure, messageOf, StepUpCancelled } from '../../api/errors'
import { useClient } from '../../app-client'
import { Button } from '../../components/ui'
import type { ConfigValue, OwnerSessionDefaults } from '../../generated/protocol'
import { agentLabel } from '../../lib/agent'
import { settingRows, type HostReading } from '../../lib/agentSettings'
import { flatConfig, sparseConfig } from '../../lib/defaults'
import { SettingRowView } from './AgentHat'
import { Group, Outcome } from './shared'

export default function AgentAll({ agent, readings, record, onSaved, onReload }: {
  agent: string; readings: HostReading[]; record: OwnerSessionDefaults
  onSaved: (record: OwnerSessionDefaults) => void; onReload: () => Promise<OwnerSessionDefaults>
}) {
  const client = useClient(), name = agentLabel(agent)
  // The record edited is the one mounted with: a later one is not rebased under the edits.
  const [base, setBase] = useState(record)
  const [edits, setEdits] = useState<Record<string, ConfigValue>>(() => flatConfig(record.config))
  const [busy, setBusy] = useState(false), [conflict, setConflict] = useState(false)
  const [error, setError] = useState<string | null>(null), [notice, setNotice] = useState<string | null>(null)
  const config = sparseConfig(edits)
  const dirty = JSON.stringify(config) !== JSON.stringify(sparseConfig(flatConfig(base.config)))
  const rows = settingRows(agent, readings, { ...flatConfig(base.config), ...edits })
  const set = (key: string, value: ConfigValue | undefined) => { setEdits(old => { const next = { ...old }; if (value === undefined) delete next[key]; else next[key] = value; return next }); setNotice(null) }
  const save = async () => {
    setBusy(true); setError(null); setNotice(null)
    try {
      const saved = await putAllHatsDefaults(client, agent, { revision: base.revision, config })
      setBase(saved); setEdits(flatConfig(saved.config)); onSaved(saved)
      setNotice(`Saved. New ${name} sessions in every hat get it, unless the hat sets its own value.`)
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
  return <Group title="For all hats" hint="Leave “Same as the host” if you have no reason to change it. Running sessions keep their settings." label={`${name} for all hats`}
    foot={<>
      <Button variant="ghost" className="ag-clear" disabled={busy || Object.keys(edits).length === 0} onClick={() => { setEdits({}); setNotice(null) }}>Clear own values</Button>
      <Button variant="ghost" disabled={busy || !dirty} onClick={() => { setEdits(flatConfig(base.config)); setConflict(false); setError(null) }}>Cancel</Button>
      <Button variant="primary" disabled={busy || !dirty || conflict} onClick={() => void save()}>{busy ? 'Saving…' : 'Save'}</Button>
    </>}>
    {rows.map(row => <SettingRowView key={row.key} agent={agent} scope="every hat" row={row} readings={readings} value={edits[row.key]} disabled={busy} onChange={value => set(row.key, value)} />)}
    {conflict && <div className="ui-row"><p className="sp-outcome form-error" role="alert">These values changed elsewhere. Your edits are kept. <Button small variant="ghost" disabled={busy} onClick={() => void reload()}>Reload and review</Button></p></div>}
    {(error || notice) && <div className="ui-row"><Outcome error={error} notice={notice} /></div>}
  </Group>
}
