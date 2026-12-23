// App access (OAuth consent; redesign 2026-12 §10, boards Main, ConsentDark,
// ConsentPhone): what the app asked for, what you allow, where, and for how
// long. Nothing is granted by default beyond seeing which hats and hosts the
// app may use: conversations, updates, control, existing sessions and an
// access that never ends are each a choice of yours, and only within the
// scopes the app requested.
import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from 'react'
import { useClient } from '../app-client'
import { messageOf } from '../api/errors'
import { Icon } from '../components/ui'
import { visible } from '../lib/text'
import { Link, useLocation } from '../router'
import '../styles/consent.css'

interface ScopeOption { id: string; name: string }
interface Pending {
  request: { request_id: string; client_id: string; client_name: string; redirect_uri: string; scope: string; resource: string; expires_at: number }
  hats: ScopeOption[]
  hosts: ScopeOption[]
}
type Selection = 'selected' | 'current' | 'future'
const SCOPE = { read: 'hennery:sessions:read', transcript: 'hennery:sessions:transcript', events: 'hennery:events:subscribe', control: 'hennery:sessions:control' } as const
const CAPACITIES = [32, 64, 128]
const DEFAULT_CAPACITY = 32
const DAYS = [1, 7, 30, 90]
const DEFAULT_DAYS = 7
/** "Never": a grant with no end date, only by this explicit choice. */
const NEVER = 0
const MODES: readonly { value: Selection; label: string }[] = [{ value: 'selected', label: 'Choose' }, { value: 'current', label: 'All current' }, { value: 'future', label: 'All, including new' }]

function callbackHost(uri: string): string { try { return new URL(uri).host } catch { return 'an invalid address' } }
/** "Acme, Private and Robot". */
export function joinNames(names: string[]): string { return names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}` }
const dayLabel = (d: number) => (d === 1 ? '1 day' : `${d} days`)

/** A checkbox row: the box names itself by the title alone, the description describes it. */
function Row({ id, title, desc, checked, disabled, off = false, sub = false, end, onChange }: {
  id: string; title: string; desc: ReactNode; checked: boolean; disabled: boolean; off?: boolean; sub?: boolean; end?: ReactNode; onChange: (checked: boolean) => void
}) {
  return <label className={`ui-row${sub ? ' ui-row-sub' : ''}${off ? ' ui-row-off' : ''}`}>
    <input type="checkbox" className="ui-box" aria-labelledby={`${id}-t`} aria-describedby={`${id}-d`} checked={checked} disabled={disabled} onChange={e => onChange(e.target.checked)} />
    <span className="ui-row-text"><span className="ui-row-title" id={`${id}-t`}>{title}</span><span className="ui-row-desc" id={`${id}-d`}>{desc}</span></span>
    {end && <span className="ui-row-end">{end}</span>}
  </label>
}

function Warn({ children, role }: { children: ReactNode; role?: 'alert' }) {
  return <div className={`ui-callout ${role ? 'ui-callout-fail' : 'ui-callout-warn'}`} role={role}><Icon name={role ? 'exclamation-circle' : 'exclamation-triangle'} size={18} /><p>{children}</p></div>
}

export default function Consent() {
  const client = useClient()
  const { search } = useLocation()
  const requestId = new URLSearchParams(search).get('request') ?? ''
  const ids = useId()
  const [pending, setPending] = useState<Pending | null>(null)
  const [hats, setHats] = useState<string[]>([])
  const [hatMode, setHatMode] = useState<Selection>('selected')
  const [hosts, setHosts] = useState<string[]>([])
  const [hostMode, setHostMode] = useState<Selection>('selected')
  const [root, setRoot] = useState('')
  const [metadata, setMetadata] = useState(false)
  const [transcript, setTranscript] = useState(false)
  const [events, setEvents] = useState(false)
  const [control, setControl] = useState(false)
  const [existing, setExisting] = useState(false)
  const [capacity, setCapacity] = useState<number | 'custom'>(DEFAULT_CAPACITY)
  const [customCapacity, setCustomCapacity] = useState('')
  const [days, setDays] = useState(DEFAULT_DAYS)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const mutation = useRef<AbortController | null>(null)
  const locked = useRef<number | null>(null)
  const generation = useRef(0)
  useEffect(() => {
    const epoch = ++generation.current
    const abort = new AbortController()
    locked.current = null
    setBusy(false); setPending(null); setError(''); setHats([]); setHosts([]); setHatMode('selected'); setHostMode('selected'); setRoot(''); setExisting(false); setMetadata(false); setTranscript(false); setControl(false); setEvents(false); setCapacity(DEFAULT_CAPACITY); setCustomCapacity(''); setDays(DEFAULT_DAYS)
    void client.request<Pending>('GET', '/api/external-oauth/requests/' + encodeURIComponent(requestId), undefined, { signal: abort.signal }).then(p => {
      if (abort.signal.aborted || epoch !== generation.current) return
      setPending(p); setMetadata(p.request.scope.split(' ').includes(SCOPE.read))
    }).catch(err => { if (!abort.signal.aborted && epoch === generation.current) setError(messageOf(err)) })
    return () => { abort.abort(); mutation.current?.abort(); generation.current++ }
  }, [client, requestId])

  const capacityValue = capacity === 'custom' ? (/^\d+$/.test(customCapacity) ? Number(customCapacity) : NaN) : capacity
  const capacityValid = Number.isInteger(capacityValue) && capacityValue >= 1 && capacityValue <= 1024
  const decide = async (allow: boolean) => {
    if (locked.current !== null || !pending || pending.request.request_id !== requestId) return
    locked.current = generation.current; setBusy(true); setError('')
    const epoch = generation.current
    const controller = new AbortController(); mutation.current = controller
    try {
      const result = await client.request<{ redirect_uri: string }>('POST', '/api/external-oauth/consent', {
        request_id: requestId, allow,
        ...(allow ? { scope: {
          hat_ids: hatMode === 'future' ? [] : hatMode === 'current' ? pending.hats.map(h => h.id) : hats,
          all_hats: hatMode === 'future',
          roots: hostMode === 'future' ? [] : (hostMode === 'current' ? pending.hosts.map(h => h.id) : hosts).map(host_id => ({ host_id, root })),
          all_hosts: hostMode === 'future',
        } } : {}),
        read_metadata: metadata, existing_sessions: existing && metadata,
        // A refusal carries the default: the end date is only part of a grant.
        expires_in_days: allow ? days : DEFAULT_DAYS,
        ...(allow && days === NEVER ? { never_expires: true } : {}),
        ...(transcript && metadata ? { read_transcript: true } : {}),
        ...(events && metadata && allow ? { read_events: true } : {}),
        ...(control && metadata ? { control_sessions: true, session_capacity: capacityValue } : {}),
      }, { signal: controller.signal })
      if (!controller.signal.aborted && epoch === generation.current) window.location.assign(result.redirect_uri)
    } catch (err) { if (!controller.signal.aborted && epoch === generation.current) setError(messageOf(err)) }
    finally { if (locked.current === epoch) locked.current = null; if (!controller.signal.aborted && epoch === generation.current) setBusy(false) }
  }
  const submit = (event: FormEvent) => { event.preventDefault(); void decide(true) }
  const toggle = (set: (f: (old: string[]) => string[]) => void, id: string) => set(old => (old.includes(id) ? old.filter(x => x !== id) : [...old, id]))
  const requested = (scope: string) => pending?.request.scope.split(' ').includes(scope) ?? false
  const shown = pending !== null && pending.request.request_id === requestId ? pending : null
  const name = shown ? visible(shown.request.client_name) : ''
  const hatNames = shown ? shown.hats.map(h => visible(h.name)) : []
  const hostNames = shown ? shown.hosts.map(h => visible(h.name)) : []
  const chosen = (all: ScopeOption[], ids: string[]) => all.filter(o => ids.includes(o.id)).map(o => visible(o.name))

  // What is still missing before access can be allowed.
  const blocked = (hatMode === 'selected' && hats.length === 0) || (hostMode === 'selected' && hosts.length === 0) ? 'Choose at least one hat and one host.'
    : hostMode !== 'future' && !root.startsWith('/') ? 'Enter a folder that starts with /, or / for every folder.'
    : control && !capacityValid ? 'Enter a number of live sessions from 1 to 1024.'
    : null

  // One sentence of what is being allowed, read out as it changes.
  const verbs = metadata ? ['see', ...(transcript ? ['read'] : []), ...(control ? ['control'] : [])] : []
  const hatText = hatMode === 'selected' ? joinNames(chosen(shown?.hats ?? [], hats)) || 'no hat yet' : hatMode === 'current' ? 'all current hats' : 'every hat, also new ones'
  const hostText = hostMode === 'selected' ? joinNames(chosen(shown?.hosts ?? [], hosts)) || 'no host yet' : hostMode === 'current' ? 'all current hosts' : 'every host, also new ones'
  const folderText = hostMode === 'future' ? '' : root === '/' ? ', in every folder' : root.startsWith('/') ? `, in ${root}` : ', in no folder yet'
  const what = metadata ? `${name} can ${joinNames(verbs)} ${existing ? 'all sessions' : 'sessions it starts'}` : `${name} can only see which hats and hosts it may use`
  const summary = `${what}, in ${hatText}, on ${hostText}${folderText}${events && metadata ? ', and gets session updates' : ''}, ${days === NEVER ? 'with no end date' : `for ${dayLabel(days)}`}.`
  const formId = `${ids}-form`

  return <main className="consent" aria-label="App access"><div className="cs-grid">
    <header className="cs-head">
      <img src="/favicon.svg" alt="" width={32} height={32} />
      <div className="cs-title">
        <h1>{shown ? <><bdi>{name}</bdi> wants to use your Hennery</> : 'App access'}</h1>
        {shown && <p>After you allow access you go back to <strong><bdi>{callbackHost(shown.request.redirect_uri)}</bdi></strong>. Continue only if you started this connection there. The app's name comes from the app itself.</p>}
      </div>
      {shown?.request.redirect_uri.startsWith('http:') && <Warn>The app is reached over plain HTTP, so another local process could be listening on its port. Confirm you started this connection.</Warn>}
      {error && <Warn role="alert"><bdi>{error}</bdi></Warn>}
      {!pending && !error && <p role="status">Loading request…</p>}
    </header>
    {shown && <>
      <form id={formId} className="cs-form" onSubmit={submit}>
        <section>
          <div className="ui-group-head"><h2>What <bdi>{name}</bdi> can do</h2></div>
          <div className="ui-group">
            <Row id={`${ids}-read`} title="See sessions" desc="Name, status, host and folder." checked={metadata} disabled={busy || !requested(SCOPE.read)} onChange={on => { setMetadata(on); if (!on) { setExisting(false); setTranscript(false); setControl(false); setEvents(false) } }} />
            <Row id={`${ids}-transcript`} sub off={!metadata} title="Read conversations" desc="Everything you and the agents wrote." checked={transcript} disabled={busy || !metadata || !requested(SCOPE.transcript)} onChange={setTranscript} />
            <Row id={`${ids}-events`} sub off={!metadata} title="Get session updates while you are away" desc={<>Sends events to <bdi>{name}</bdi>. Does not let it act.</>} checked={events} disabled={busy || !metadata || !requested(SCOPE.events)} onChange={setEvents} />
            <Row id={`${ids}-control`} sub off={!metadata} title="Start and control sessions" desc="Sends prompts, answers forms, changes model and permission mode." checked={control} disabled={busy || !metadata || !requested(SCOPE.control)} onChange={setControl} end={<span className="ui-status ui-status-warn">High impact</span>} />
            {control && metadata && <div className="ui-row ui-row-sub cs-cap">
              <div className="ui-row-text"><span className="ui-row-title">Live sessions at once</span><span className="ui-row-desc">Parked sessions count. Closed sessions do not.</span>{!capacityValid && <span id={`${ids}-cap-err`} className="ui-error">Enter a number from 1 to 1024.</span>}</div>
              <div className="cs-cap-pick">
                <div className="ui-seg" role="group" aria-label="Live sessions at once">
                  {CAPACITIES.map(n => <button key={n} type="button" aria-pressed={capacity === n} disabled={busy} onClick={() => setCapacity(n)}>{n}</button>)}
                  <button type="button" aria-pressed={capacity === 'custom'} disabled={busy} onClick={() => { setCustomCapacity(c => c || String(capacity === 'custom' ? DEFAULT_CAPACITY : capacity)); setCapacity('custom') }}>Custom</button>
                </div>
                {capacity === 'custom' && <input className="text-input cs-num" inputMode="numeric" aria-label="Custom number of live sessions, 1 to 1024" aria-invalid={!capacityValid} aria-describedby={capacityValid ? undefined : `${ids}-cap-err`} placeholder="1-1024" disabled={busy} value={customCapacity} onChange={e => setCustomCapacity(e.target.value.trim())} />}
              </div>
            </div>}
          </div>
        </section>
        <section>
          <div className="ui-group-head"><h2>Where</h2></div>
          <div className="ui-group">
            <div className="ui-row cs-where">
              <div className="ui-row-text cs-where-l"><span className="ui-row-title">Hats</span></div>
              <div className="cs-where-r">
                <div className="ui-seg" role="group" aria-label="Hats">{MODES.map(m => <button key={m.value} type="button" aria-pressed={hatMode === m.value} disabled={busy} onClick={() => setHatMode(m.value)}>{m.label}</button>)}</div>
                {hatMode === 'selected' && <div className="cs-picks" role="group" aria-label="Chosen hats">{shown.hats.map(h => <label key={h.id} className="cs-pick"><input type="checkbox" className="ui-box" checked={hats.includes(h.id)} disabled={busy} onChange={() => toggle(setHats, h.id)} /><span><bdi>{visible(h.name)}</bdi></span></label>)}</div>}
                {hatMode === 'current' && <span className="ui-hint">{joinNames(hatNames) || 'No hat yet'}. A new hat needs a new approval.</span>}
                {hatMode === 'future' && <span className="ui-hint">Hats you create later are included.</span>}
              </div>
            </div>
            <div className="ui-row cs-where">
              <div className="ui-row-text cs-where-l"><span className="ui-row-title">Hosts</span></div>
              <div className="cs-where-r">
                <div className="ui-seg" role="group" aria-label="Hosts">{MODES.map(m => <button key={m.value} type="button" aria-pressed={hostMode === m.value} disabled={busy} onClick={() => setHostMode(m.value)}>{m.label}</button>)}</div>
                {hostMode === 'selected' && <div className="cs-picks" role="group" aria-label="Chosen hosts">{shown.hosts.map(h => <label key={h.id} className="cs-pick"><input type="checkbox" className="ui-box" checked={hosts.includes(h.id)} disabled={busy} onChange={() => toggle(setHosts, h.id)} /><span><bdi>{visible(h.name)}</bdi></span></label>)}</div>}
                {hostMode === 'current' && <span className="ui-hint">{joinNames(hostNames) || 'No host yet'}. A new host needs a new approval.</span>}
                {hostMode === 'future' && <span className="ui-hint">Every folder on every host, also hosts you pair later. Still only within the allowed hats.</span>}
              </div>
            </div>
            {hostMode !== 'future' && <div className="ui-row cs-where">
              <label className="ui-row-text cs-where-l" htmlFor={`${ids}-root`}><span className="ui-row-title">Folder</span></label>
              <div className="cs-where-r cs-folder">
                <input id={`${ids}-root`} className="text-input cs-mono" disabled={busy} value={root} onChange={e => setRoot(e.target.value)} aria-describedby={`${ids}-root-h`} placeholder="/home/you/project" />
                <span id={`${ids}-root-h`} className="ui-hint">Includes subfolders, on each chosen host. Enter / for every folder.</span>
              </div>
            </div>}
            <label className="ui-row">
              <span className="ui-row-text"><span className="ui-row-title" id={`${ids}-existing-t`}>Include sessions that already exist</span><span className="ui-row-desc" id={`${ids}-existing-d`}>Otherwise <bdi>{name}</bdi> only sees sessions it starts itself.</span></span>
              <span className="ui-row-end"><input type="checkbox" className="ui-box" aria-labelledby={`${ids}-existing-t`} aria-describedby={`${ids}-existing-d`} checked={existing} disabled={busy || !metadata} onChange={e => setExisting(e.target.checked)} /></span>
            </label>
          </div>
        </section>
        <section>
          <div className="ui-group-head"><h2>For how long</h2></div>
          <div className="ui-group">
            <div className="ui-row cs-when">
              <div className="ui-row-text"><span className="ui-row-title">Access ends after</span><span className="ui-row-desc">You can revoke it earlier in Settings.</span></div>
              <div className="ui-seg" role="group" aria-label="Access ends after">
                {DAYS.map(d => <button key={d} type="button" aria-pressed={days === d} disabled={busy} onClick={() => setDays(d)}>{dayLabel(d)}</button>)}
                <button type="button" className="cs-never" aria-pressed={days === NEVER} aria-label="Never, risky" disabled={busy} onClick={() => setDays(NEVER)}><Icon name="exclamation-triangle" size={14} />Never</button>
              </div>
            </div>
          </div>
        </section>
      </form>
      <section className="cs-decide" aria-label="Your decision">
        <div className="ui-group cs-sum">
          <div><h2>What you are allowing</h2><p aria-live="polite">{summary}</p></div>
          {control && metadata && <Warn><bdi>{name}</bdi> can choose a permission mode in which the agent does not ask before acting. Control also covers answering forms, sending images, editing queued prompts, and renaming, pinning or cloning sessions. Permission requests the agent raises still need your approval in Hennery.</Warn>}
          {days === NEVER && <Warn>Access never ends on its own. It lasts until you revoke it in Settings.</Warn>}
          <div className="cs-buttons">
            <button type="button" className="btn btn-secondary" disabled={busy} onClick={() => void decide(false)}>Deny</button>
            <button type="submit" form={formId} className="btn btn-primary" disabled={busy || blocked !== null}>Allow access</button>
          </div>
          {blocked && <span className="ui-hint">{blocked}</span>}
        </div>
        <details>
          <summary>Technical details</summary>
          <dl className="facts">
            <dt>Client id</dt><dd><bdi>{visible(shown.request.client_id)}</bdi></dd>
            <dt>Returns to</dt><dd><bdi>{visible(shown.request.redirect_uri)}</bdi></dd>
            <dt>Requested scopes</dt><dd><bdi>{visible(shown.request.scope)}</bdi></dd>
          </dl>
        </details>
        <p className="cs-links"><Link to="/settings/apps">Connected apps</Link> · <Link to="/settings">Settings</Link></p>
      </section>
    </>}
  </div></main>
}
