import { useState } from 'react'
import { messageOf } from '../../api/errors'
// A divider for what happened to the session rather than in its
// conversation (frontend spec §6.1): one plain label per marker kind, the
// reason in words where it is known (else the code as sent), and any text
// behind a disclosure, as text.
import type { MarkerKind } from '../../generated/view'
import { clockTime } from '../../lib/time'
import Notice from './Notice'
import type { ItemEnv, ItemOf } from './types'

type MarkerItem = ItemOf<'marker'>

/** Every kind but `notice`, which is no divider (Notice.tsx). */
export const MARKER_LABEL: Record<Exclude<MarkerKind, 'notice'>, string> = {
  parked: 'Parked',
  resumed: 'Resumed',
  closed: 'Closed',
  host_restarted: 'The host restarted',
  host_offline: 'Host offline',
  host_back: 'Host back',
  turn_interrupted: 'The turn was interrupted',
  turn_failed: 'The turn failed',
  turn_cancelled: 'The turn was stopped',
  turn_not_delivered: 'The turn was not delivered',
  start_not_delivered: 'The start was not delivered',
  start_failed: 'The session failed to start',
  adapter_exited: 'The agent’s process exited',
  transcript_gap: 'Part of the transcript is missing',
  host_note: 'A note from the host',
  conflict: 'The host sent a conflicting update',
  hat_reassigned: 'Moved to another hat',
  elided: 'This turn holds more than is shown here',
}

/** Known reason codes, in words, by marker kind. */
const REASON: Partial<Record<MarkerKind, Record<string, string>>> = {
  parked: {
    idle: 'it was idle',
    operator: 'on request',
    adapter_exited: 'the agent’s process exited',
  },
  host_offline: {
    host_offline: 'the host went offline',
    host_revoked: 'the host was revoked',
  },
  turn_failed: {
    auth_required: 'sign in to the runtime on the host',
    refusal: 'the runtime declined the request. You can continue with the parts it allows.',
  },
  start_failed: {
    agent_has_no_record: 'the agent has no record of this session',
    agent_not_logged_in: 'the agent is not logged in on the host',
    load_unsupported: 'the agent cannot open an earlier session',
    start_failed: 'the agent could not start',
    configuration_unavailable: 'the runtime no longer offers the required settings',
    runtime_unavailable: 'the runtime is not available on the host',
    adapter_failed: 'the agent’s adapter failed',
    cwd_unavailable: 'the working directory is not available on the host',
    catalog_unavailable: 'the runtime’s settings could not be checked',
    busy: 'the runtime stayed busy while its settings were checked',
    timeout: 'checking the runtime’s settings timed out',
    mcp_isolation_unavailable: 'the host could not isolate this agent’s MCP servers',
    hook_sets_unsupported: 'the host cannot apply the assigned hook sets',
    hook_sets_refused: 'the agent did not accept the assigned hook sets',
    hook_sets_conflict: 'the running agent has different hook sets',
    start_not_delivered: 'the start never reached the host',
    host_offline: 'the host went offline before it started',
    host_revoked: 'the host was revoked',
    unknown_agent: 'the host does not know this agent',
  },
  host_note: {
    config_failed: 'a setting did not take',
    reapply_failed: 'a setting could not be applied again',
    cancel_unanswered: 'a question was left unanswered when the turn stopped',
    replay_unknown_dropped: 'history of an unknown kind was left out',
    agent_home_moved: 'the agent’s data directory moved',
  },
  elided: {
    items: 'too many items',
    bytes: 'too much text',
    questions: 'too many questions',
  },
}

/** The reason in words; an unknown code is shown as sent. */
export function reasonWords(kind: MarkerKind, reason: string): string {
  // Own keys only, at both levels: a kind of `__proto__` must not reach
  // the prototype's `toString`.
  const known = Object.hasOwn(REASON, kind) ? REASON[kind] : undefined
  if (known && Object.hasOwn(known, reason)) return known[reason]
  if (kind === 'transcript_gap') return `host events ${reason}`
  if (kind === 'conflict') return `at host event ${reason}`
  return reason
}

export function markerLabel(kind: string): string {
  return Object.hasOwn(MARKER_LABEL, kind) ? MARKER_LABEL[kind as keyof typeof MARKER_LABEL] : 'Something happened'
}

export default function Marker({ item, env }: { item: MarkerItem; env: ItemEnv }) {
  if (item.marker === 'notice') return <Notice item={item} />
  const clock = clockTime(item.ts)
  const known = Object.hasOwn(MARKER_LABEL, item.marker)
  const backgroundSummary = item.marker === 'host_note' && item.reason === 'Background tasks finished'
  const hat = (id: string | undefined) => (id ? (env.hatName?.(id) ?? id) : 'no hat')
  return (
    <div className={'marker fade-in marker-' + (known ? item.marker : 'unknown')}>
      <div className="divider">
        <span>
          {backgroundSummary ? 'Background tasks finished' : markerLabel(item.marker)}
          {!known && (
            <>
              {' '}
              (<bdi>{item.marker}</bdi>)
            </>
          )}
          {item.marker === 'hat_reassigned' && (
            <>
              : from <bdi>{hat(item.from)}</bdi> to <bdi>{hat(item.to)}</bdi>
            </>
          )}
          {item.reason && !backgroundSummary && (
            <>
              {' '}
              (<bdi>{reasonWords(item.marker, item.reason)}</bdi>)
            </>
          )}
          {clock && <span className="marker-when"> · {clock}</span>}
        </span>
        {item.marker === 'turn_not_delivered' && env.onSendAgain && item.about_turn && (
          <button type="button" className="btn btn-ghost btn-sm" onClick={() => env.onSendAgain?.(item)}>
            Send again
          </button>
        )}
      </div>
      {item.marker === 'turn_failed' && env.continuation?.eventId === item.version && (
        <ContinueAfterFailure item={item} schedule={env.continuation.schedule} />
      )}
      {backgroundSummary && item.text && <p className="background-summary">{item.text}</p>}
      {item.text && !backgroundSummary && (
        <details className="marker-text">
          <summary>Details</summary>
          <pre>{item.text}</pre>
        </details>
      )}
      {item.marker === 'elided' && <p className="item-note">Scroll up to load the rest of this turn.</p>}
    </div>
  )
}

function ContinueAfterFailure({ item, schedule }: { item: MarkerItem; schedule: (at: number) => Promise<void> }) {
  const reset = item.reset_at_ms
  const [manual, setManual] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const automatic = reset !== undefined && reset > Date.now()
  const at = automatic ? reset : Date.parse(manual)
  async function submit() {
    setBusy(true)
    setError('')
    try { await schedule(at) }
    catch (err) { setError(messageOf(err)) }
    finally { setBusy(false) }
  }
  const action = <button type="button" className="btn btn-ghost btn-sm" disabled={busy || !(at > Date.now())} onClick={() => void submit()}>
    {automatic ? `Continue after reset · ${new Date(at).toLocaleString()}` : 'Schedule continuation'}
  </button>
  return <div className="marker-text">
    {automatic ? action : <details>
      <summary>Continue later</summary>
      <label>Local time <input type="datetime-local" value={manual} onChange={event => setManual(event.target.value)} /></label>
      {action}
    </details>}
    {error && <p role="alert">{error}</p>}
  </div>
}
