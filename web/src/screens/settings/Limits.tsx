// Session limits (redesign 2026-12 §9, `SettingsLimits`): when idle
// sessions are parked, and how many child sessions a parent may start.
// They apply to every hat and host. The idle choice saves as it changes;
// the child limits save together, after a confirmation.
import { useEffect, useRef, useState, type FormEvent } from 'react'
import { delegationLimits, setDelegationLimits } from '../../api/delegation'
import { messageOf, StepUpCancelled } from '../../api/errors'
import { useClient } from '../../app-client'
import { Button } from '../../components/ui'
import type { IdleParkingSettings, OperatorDelegationLimits } from '../../generated/protocol'
import { useResource } from '../../hooks/useResource'
import { Text } from '../../lib/text'
import { Callout, Group, Outcome, Row, SettingsPage } from './shared'

const PARKING = '/api/settings/idle-parking'
/** The idle choices: the host's setting, a few timeouts, never. */
const IDLE = [
  { value: 'host', label: 'Use the host setting (30 min)' },
  { value: '900', label: 'After 15 minutes' }, { value: '1800', label: 'After 30 minutes' }, { value: '3600', label: 'After an hour' },
  { value: '7200', label: 'After 2 hours' }, { value: '14400', label: 'After 4 hours' }, { value: '0', label: 'Never' },
]
/** The select's value for a saved setting: a preset, `custom` for other
 *  whole minutes, or the seconds themselves when not whole minutes. */
const idleValue = (s: IdleParkingSettings) => s.idle_timeout_secs === null ? 'host' : IDLE.some(o => o.value === String(s.idle_timeout_secs)) ? String(s.idle_timeout_secs) : s.idle_timeout_secs % 60 === 0 ? 'custom' : String(s.idle_timeout_secs)
const idleLabel = (secs: number) => secs % 3600 === 0 ? `After ${secs / 3600} hours` : secs % 60 === 0 ? `After ${secs / 60} minutes` : `After ${secs} seconds`
/** Whole minutes, 1 up to what the collector takes in seconds. */
const MAX_MINUTES = Math.floor(4294967295 / 60)
const validMinutes = (text: string) => /^\d+$/.test(text) && Number(text) >= 1 && Number(text) <= MAX_MINUTES

const FIELDS = [
  { key: 'children', title: 'Open at once, per parent', hint: 'Default 8', fallback: 8 },
  { key: 'starts_per_operator_epoch', title: 'Started per message from you', hint: 'Default 32. Closing a child does not reset the count.', fallback: 32 },
  { key: 'automatic_wakes_per_operator_epoch', title: 'Times children can wake their parent', hint: 'Default 20. After that, updates wait for your next message.', fallback: 20 },
] as const
type Values = Record<keyof OperatorDelegationLimits, string>
const strings = (v: OperatorDelegationLimits): Values => ({ children: String(v.children), starts_per_operator_epoch: String(v.starts_per_operator_epoch), automatic_wakes_per_operator_epoch: String(v.automatic_wakes_per_operator_epoch) })

export default function Limits() {
  const client = useClient()
  const parking = useResource(() => client.request<IdleParkingSettings>('GET', PARKING), [client])
  const limits = useResource(() => delegationLimits(client), [client])
  return <SettingsPage title="Session limits" lead="Brakes that keep agents from starting too much. They apply to every hat and host.">
    <Group title="Idle sessions" hint="A parked session can be resumed at any time.">
      {parking.error && <Row title="Parking settings could not be read" hint={<Text>{parking.error}</Text>}><Button small variant="ghost" onClick={parking.reload}>Retry parking settings</Button></Row>}
      {!parking.data && !parking.error && <Row title="Loading parking settings…" />}
      {parking.data && <Idle saved={parking.data} onSaved={parking.set} />}
    </Group>
    <Group title="Child sessions" hint="Stops a parent from starting too many. Each limit can be 1 to 64." label="Child sessions">
      {limits.error && <Row title="Child limits could not be read" hint={<Text>{limits.error}</Text>}><Button small variant="ghost" onClick={limits.reload}>Retry delegation limits</Button></Row>}
      {!limits.data && !limits.error && <Row title="Loading child limits…" />}
      {limits.data && <Children saved={limits.data} />}
    </Group>
    <Callout>Hosts that are offline apply this when they reconnect.</Callout>
  </SettingsPage>
}

function Idle({ saved, onSaved }: { saved: IdleParkingSettings; onSaved: (value: IdleParkingSettings) => void }) {
  const client = useClient()
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null), [notice, setNotice] = useState<string | null>(null)
  const savedValue = idleValue(saved)
  const savedMinutes = savedValue === 'custom' ? String(saved.idle_timeout_secs! / 60) : ''
  // The choice shown: a preset saves as it changes; "Custom" takes whole
  // minutes and saves on request, so a saved value never changes on its own.
  const [picked, setPicked] = useState<{ value: string; minutes: string } | null>(null)
  const value = picked?.value ?? savedValue
  const shownMinutes = picked?.minutes ?? savedMinutes
  const options = [...IDLE.slice(0, -1), { value: 'custom', label: 'Custom…' }, IDLE[IDLE.length - 1]]
  if (!options.some(o => o.value === savedValue)) options.splice(options.length - 1, 0, { value: savedValue, label: idleLabel(Number(savedValue)) })
  const save = async (secs: number | null) => {
    setBusy(true); setError(null); setNotice(null)
    try { onSaved(await client.request<IdleParkingSettings>('PUT', PARKING, { idle_timeout_secs: secs })); setPicked(null); setNotice('Parking settings saved.') }
    catch (err) { setError(`Parking settings could not be saved. ${messageOf(err)}`) } finally { setBusy(false) }
  }
  const change = (next: string) => {
    if (next === 'custom') { setPicked({ value: 'custom', minutes: shownMinutes }); setNotice(null); return }
    setPicked(null)
    void save(next === 'host' ? null : Number(next))
  }
  const custom = value === 'custom'
  const minutesOk = validMinutes(shownMinutes)
  const dirty = custom && (savedValue !== 'custom' || shownMinutes !== savedMinutes)
  return <>
    <Row title="Park idle sessions" hint="Never while a session works, waits for you or is pinned.">
      <select className="ui-select" aria-label="Park idle sessions" value={value} disabled={busy} onChange={e => change(e.target.value)}>{options.map(o => <option key={o.value} value={o.value}>{o.label}</option>)}</select>
    </Row>
    {custom && <Row title="Minutes idle before parking" hint={minutesOk || shownMinutes === '' ? 'Whole minutes, 1 or more.' : <span className="form-error">Whole minutes, 1 or more.</span>}>
      <span className="sp-inline">
        <input type="number" inputMode="numeric" className="text-input sp-num" aria-label="Minutes idle before parking" min={1} max={MAX_MINUTES} step={1} value={shownMinutes} disabled={busy} aria-invalid={shownMinutes !== '' && !minutesOk} onChange={e => { setPicked({ value: 'custom', minutes: e.target.value }); setNotice(null) }} />
        <Button small variant="primary" disabled={busy || !minutesOk || !dirty} onClick={() => void save(Number(shownMinutes) * 60)}>Save minutes</Button>
      </span>
    </Row>}
    {(error || notice) && <div className="ui-row"><Outcome error={error} notice={notice} /></div>}
  </>
}

function Children({ saved }: { saved: OperatorDelegationLimits }) {
  const client = useClient()
  const [values, setValues] = useState(() => strings(saved))
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null), [notice, setNotice] = useState<string | null>(null)
  const running = useRef(false), live = useRef(true)
  useEffect(() => { live.current = true; return () => { live.current = false } }, [])
  const valid = FIELDS.every(({ key }) => /^\d+$/.test(values[key]) && Number(values[key]) >= 1 && Number(values[key]) <= 64)
  const clean = FIELDS.every(({ key }) => values[key] === String(saved[key]))
  const save = async (event: FormEvent) => {
    event.preventDefault()
    if (running.current || !valid) return
    running.current = true; setBusy(true); setError(null); setNotice(null)
    try {
      await client.confirm()
      if (!live.current) return
      const result = await setDelegationLimits(client, { children: Number(values.children), starts_per_operator_epoch: Number(values.starts_per_operator_epoch), automatic_wakes_per_operator_epoch: Number(values.automatic_wakes_per_operator_epoch) }, { stepUp: false })
      if (live.current) { setValues(strings(result)); Object.assign(saved, result); setNotice('Child limits saved.') }
    } catch (err) {
      if (live.current) setError(err instanceof StepUpCancelled ? 'Save cancelled. Your changes have not been saved.' : `Child limits could not be saved. ${messageOf(err)}`)
    } finally { running.current = false; if (live.current) setBusy(false) }
  }
  return <form onSubmit={event => void save(event)} aria-label="Child sessions">
    {FIELDS.map(({ key, title, hint }) => <Row key={key} title={title} hint={hint}>
      <input className="text-input sp-num" type="number" inputMode="numeric" min={1} max={64} step={1} required aria-label={title} value={values[key]} disabled={busy} onChange={e => { setValues(old => ({ ...old, [key]: e.target.value })); setNotice(null) }} />
    </Row>)}
    {/* Always in the page, so a screen reader hears the text when it comes. */}
    <div className="ui-row sp-live"><p className="sp-outcome form-error" aria-live="polite">{valid ? '' : 'Each limit must be a whole number from 1 to 64.'}</p></div>
    {(error || notice) && <div className="ui-row"><Outcome error={error} notice={notice} /></div>}
    <div className="ui-row-foot">
      <Button variant="ghost" disabled={busy} onClick={() => { setValues({ children: '8', starts_per_operator_epoch: '32', automatic_wakes_per_operator_epoch: '20' }); setNotice(null) }}>Reset to defaults</Button>
      <Button variant="primary" type="submit" disabled={busy || !valid || clean}>{busy ? 'Saving…' : 'Save'}</Button>
    </div>
  </form>
}
