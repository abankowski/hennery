// Needs you (redesign 2026-12 §3): the sessions waiting on you as cards,
// grouped "Waiting for your answer" (a question: answered on the card or
// in the session) and "Worth a look" (a failure or a report to
// acknowledge). Empty, it says what runs and that a notification comes.
import { useEffect, useRef, useState } from 'react'
import { relTime } from '../lib/time'
import { useNow } from '../hooks/useNow'
import { Link } from '../router'
import { agentLabel } from '../lib/agent'
import { matchesStatus } from '../lib/status'
import { useSessionScope } from './SessionScope'
import AttentionPreview, { AttentionPreviews, waitsForAnswer } from './AttentionPreview'
import { moveListFocus } from './SessionList'
import { HatChip, Icon } from './ui'
import SessionName, { useSessionNames } from './SessionNames'
import type { SessionSummary } from '../generated/view'

export default function NeedsYouQueue() {
  const scope = useSessionScope(), now = useNow(60_000)
  const scan = useRef({ key: '', remaining: 2 })
  const list = scope?.list
  const names = useSessionNames(scope?.attentionRows ?? [])
  const [showDismissed, setShowDismissed] = useState(false)
  useEffect(() => setShowDismissed(false), [scope?.hat])
  useEffect(() => {
    if (!list) return
    if (scan.current.key !== list.queryKey) scan.current = { key: list.queryKey, remaining: 2 }
    if (list.loading || list.loadingMore || list.error || !list.hasMore || scan.current.remaining === 0) return
    scan.current.remaining--
    void list.loadMore()
  }, [list?.queryKey, list?.loading, list?.loadingMore, list?.hasMore, list?.error, list?.loadMore])
  if (!scope || !list) return null
  const rows = scope.attentionRows
  const dismissedCount = rows.filter(row => scope.isAttentionDismissed(row.session_id)).length
  const shownCount = rows.length - dismissedCount
  const total = list.counts.waiting
  const complete = !list.loading && !list.hasMore && !list.error
  const running = list.counts.tabs?.running ?? list.shown.filter(s => matchesStatus(s, 'running')).length
  const background = list.counts.tabs?.background ?? list.shown.filter(s => matchesStatus(s, 'background')).length
  const card = (session: SessionSummary, look: boolean) => {
    const hat = scope.hats?.find(h => h.id === session.hat_id)
    const dismissed = scope.isAttentionDismissed(session.session_id)
    return <article key={session.session_id} className={'nyc attention-card' + (look ? ' al' : '') + (dismissed ? ' attention-dismissed' : '') + (session.unseen ? ' session-unseen' : '')} hidden={dismissed && !showDismissed} aria-label={names(session).text}>
      <AttentionPreview session={session} time={relTime(session.last_event_at, now)} title={<SessionName session={session} />}
        meta={<p className="nyc-m attention-origin"><HatChip colour={hat?.colour}><bdi>{hat?.name || 'Unknown hat'}</bdi></HatChip><span><bdi>{scope.hostNames.get(session.host_id) || 'Unknown host'}</bdi> · <bdi>{agentLabel(session.agent)}</bdi></span>{session.family?.parent && <span className="attention-parent">Child of <SessionName session={session.family.parent} /></span>}</p>} />
    </article>
  }
  // Dismissed cards stay mounted, hidden: each reads its request to learn
  // whether what was dismissed is still what is asked.
  const shownIn = (group: SessionSummary[]) => group.filter(row => showDismissed || !scope.isAttentionDismissed(row.session_id)).length
  const answers = rows.filter(waitsForAnswer), looks = rows.filter(row => !waitsForAnswer(row))
  return <section className="needs-queue ny" aria-label="Attention queue" onKeyDown={moveListFocus}>
    <p className="sr-only queue-heading"><span>{list.loading ? 'Checking attention…' : complete ? `${total} ${total === 1 ? 'session needs' : 'sessions need'} you` : `${total} sessions needing you shown`}</span></p>
    {list.error && <p role="alert" className="form-error"><bdi>{list.error}</bdi></p>}
    {list.stream === 'reconnecting' && <p role="status">Reconnecting…</p>}
    {list.loading && <p role="status" className="list-note">Loading attention…</p>}
    {!list.loading && !shownCount && !showDismissed && (complete
      ? <div className="empty"><span className="gone-i"><Icon name="check" size={24} /></span><h2>Nothing needs you</h2><p>{running} {running === 1 ? 'session is' : 'sessions are'} running, {background} {background === 1 ? 'waits' : 'wait'} in the background. You get a notification when one asks.</p><div className="gone-a"><Link to="/sessions" className="btn btn-secondary">See sessions</Link></div></div>
      : <p className="queue-empty list-note">No requests to show yet</p>)}
    <div className="nyl attention-grid"><AttentionPreviews>
      {shownIn(answers) > 0 && <h2 className="s-g">Waiting for your answer <span className="s-n">{shownIn(answers)}</span></h2>}
      {answers.map(row => card(row, false))}
      {shownIn(looks) > 0 && <h2 className="s-g">Worth a look <span className="s-n">{shownIn(looks)}</span></h2>}
      {looks.map(row => card(row, true))}
      <div className="ny-more">
        {!list.loading && list.hasMore && <button type="button" className="btn btn-ghost btn-sm" disabled={list.loadingMore} onClick={() => { scan.current.remaining = 2; void list.loadMore() }}>{list.loadingMore ? 'Loading…' : 'Load more'}</button>}
        {dismissedCount > 0 && <button type="button" className="btn btn-ghost btn-sm queue-dismissed-toggle" aria-expanded={showDismissed} onClick={() => setShowDismissed(value => !value)}>{showDismissed ? 'Hide' : 'Show'} {dismissedCount} dismissed</button>}
      </div>
    </AttentionPreviews></div>
    {shownCount > 0 && <p className="keys queue-keys"><kbd>J</kbd><kbd>K</kbd> next and previous <kbd>1</kbd>–<kbd>3</kbd> answer <kbd>↵</kbd> open</p>}
  </section>
}
