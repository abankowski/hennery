// One row of the session list (redesign 2026-12 §4; frontend spec §5): a
// state icon, the title with the branch under it (and the hat's letter
// when the list spans hats), what the session does now, its host, agent
// and model, and when it last changed. A phone keeps the icon, the title,
// the doing line and the time. The title is the link to the session, so a
// new tab works; the row's other cells belong to the same link by its
// stretched hit area. Unseen rows carry a bold title. A failed session's
// reason is on the icon's hover, and a tap on "Why it failed" beside the
// link shows it (a button inside the link would open the session).
import { memo, useState } from 'react'
import type { SessionSummary } from '../generated/view'
import type { HatItem } from '../generated/protocol'
import { agentLabel, modelLabel } from '../lib/agent'
import { BackgroundCount } from './BackgroundTasks'
import { needsOperator, statusOf } from '../lib/status'
import { basename, relTime } from '../lib/time'
import { Link } from '../router'
import { Icon } from './ui'
import { useSessionName } from './SessionNames'
import SessionRowMenu from './SessionRowMenu'
import { useListSessionActions } from './SessionListActions'
import { HatLetter } from './HatSwitch'
import { AttentionLine } from './AttentionPreview'

export function sessionPath(id: string): string {
  return `/sessions/${encodeURIComponent(id)}`
}

/** The row's title and its second line's place. */
export function rowText(s: SessionSummary): { title: string; where: string } {
  const dir = basename(s.cwd)
  const title = s.title || dir || s.session_id
  const where = s.git_branch || dir
  return { title, where: where === title ? '' : where }
}

export interface RowSelection { checked: boolean; disabled: boolean; onCheckedChange: (checked: boolean) => void }
interface Props {
  session: SessionSummary
  selected: boolean
  selection?: RowSelection
  hostName?: string
  /** The session's hat, shown as its letter when the list spans hats. */
  hat?: HatItem
  /** The list's clock (`useNow`): the relative time moves with it. */
  now: number
  indent?: boolean
  childrenCount?: number
  childrenStatus?: string
  expanded?: boolean
  onToggleChildren?: (id: string) => void
}

const ICON = { attn: 'hand-raised', run: 'play-circle', wait: 'clock', idle: 'minus-circle', fail: 'exclamation-circle', background: 'clock' } as const

function SessionRow({ session, selected, selection, hostName, hat, now, indent, childrenCount = 0, childrenStatus, expanded = false, onToggleChildren }: Props) {
  const [why, setWhy] = useState(false)
  const actions = useListSessionActions()
  const status = statusOf(session)
  const name = useSessionName(session)
  const title = name.text, place = session.git_branch || basename(session.cwd)
  const where = place === title ? '' : place
  const reason = status.tone === 'fail' ? session.failure_reason : undefined
  const markerTitle = reason ? `${status.label}: ${reason}` : status.label
  const parked = status.resume
  return <div className={'srow sess-item' + (session.unseen ? ' new' : '') + (selection ? ' sel sess-selecting' : '') + (selected ? ' on' : '') + (indent ? ' s-child sess-child' : '')} data-session-id={session.session_id} onContextMenu={event => {
    const trigger = event.currentTarget.querySelector<HTMLButtonElement>('.session-row-actions button')
    if (actions && trigger) { event.preventDefault(); actions.show(session, trigger) }
  }}>
    {selection && <label className="session-checkbox srow-check"><input type="checkbox" aria-label={`Select ${title}`} checked={selection.checked} disabled={selection.disabled || session.lifecycle === 'closed'} onChange={event => selection.onCheckedChange(event.target.checked)} /></label>}
    <span className={'s-i sess-led led-' + status.tone} role="img" aria-label={status.label} title={markerTitle}>{status.tone === 'background' ? <span className="background-ring" aria-hidden="true" /> : status.label === 'Parked' || status.label === 'Host offline' ? <Icon name="pause" size={16} /> : <Icon name={ICON[status.tone]} size={16} />}</span>
    <span className="s-t">
      <Link to={sessionPath(session.session_id)} data-session-link className={'sess' + (selected ? ' active' : '') + (session.unseen ? ' session-unseen' : '')} aria-current={selected ? 'page' : undefined}>
        <span className="sess-row1">
          {indent && <span className="sess-branch" aria-hidden="true">↳</span>}
          {session.unseen && <span className="unseen-dot" role="img" aria-label="Unseen" title="New activity you have not seen" />}
          <span className="sess-name"><bdi className={name.provisional ? 'session-name-provisional' : undefined}>{title}</bdi></span>
          {hat && <HatLetter name={hat.name} colour={hat.colour} small />}
        </span>
        {where && <small className="sess-where"><bdi>{where}</bdi></small>}
      </Link>
      {childrenCount > 0 && <button type="button" className="sess-children" disabled={selection?.disabled} aria-expanded={expanded} aria-label={`↳ ${childrenCount} ${childrenCount === 1 ? 'child' : 'children'}`} aria-description={childrenStatus || undefined} title={childrenStatus || 'Open the family to review child sessions'} onClick={() => onToggleChildren?.(session.session_id)}><span>↳ {childrenCount} {childrenCount === 1 ? 'child' : 'children'}</span>{childrenStatus && <span className="sess-children-status">{childrenStatus}</span>}</button>}
      {reason && <>
        <button type="button" className="sess-why" aria-expanded={why} onClick={() => setWhy(open => !open)}>Why it failed</button>
        {why && <p className="sess-reason"><bdi>{reason}</bdi></p>}
      </>}
    </span>
    <span className={'s-d row-status row-status-' + status.tone + (status.tone === 'attn' ? ' s-ask' : '')}>
      {status.tone === 'attn' && needsOperator(session) ? <AttentionLine session={session} /> : parked ? <span>{status.label === 'Host offline' ? 'Host offline, resumes when it returns' : 'Parked, resumes when you write'}</span> : <span className={'sess-flag sess-flag-' + status.tone}>{status.label}</span>}
      <BackgroundCount value={session.background} stale={session.presumed_parked} />
      {parked && <span className="sess-resume">Resume</span>}
    </span>
    <span className="s-h sess-machine"><bdi className="sess-cell-truncate" title={hostName}>{hostName || 'Unknown host'}</bdi></span>
    <span className="s-a sess-agent"><bdi className="sess-cell-truncate" title={session.model}>{agentLabel(session.agent)}</bdi>{session.model && <small><bdi>{modelLabel(session.model)}</bdi></small>}</span>
    <span className="s-l sess-time">{relTime(session.last_event_at, now)}</span>
    {!selection && <SessionRowMenu session={session} />}
  </div>
}
export default memo(SessionRow)
