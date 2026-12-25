// The rail (redesign 2026-12 §1): the H mark and the search field, the one
// hat switch, five destinations, Recent and Pinned sessions, and at the
// bottom how many hosts are online and the collapse button. Everything that
// configures Hennery lives under Settings; in the Settings area the hat
// switch gives way to "Back".
import { useSessionScope, WaitingBadge } from './SessionScope'
import { Link } from '../router'
import { isSettingsView, LABEL, PATH, railViews, type View } from '../lib/views'
import { Icon, type IconName } from './ui'
import CommandEntry from './CommandEntry'
import HatSwitch, { HatLetter } from './HatSwitch'
import { McpBadge } from './McpScope'
import { recentSessionTargets, sidebarSessions } from '../lib/sessionHistory'
import { sessionName } from './SessionNames'
import { sessionPath } from './SessionRow'
import { recentStatus } from '../lib/recentStatus'
import { isMac } from '../lib/commands'
import type { SessionSummary } from '../generated/view'
import type { HatItem } from '../generated/protocol'
import UsageTiles from './UsageTiles'
import { useAccountUsage } from '../hooks/useAccountUsage'
export const NAV_ICON: Record<View, IconName> = { work: 'list-bullet', 'needs-you': 'hand-raised', sessions: 'chat-bubble-left-right', new: 'plus', claude: 'command-line', codex: 'code-bracket', grok: 'cpu-chip', hosts: 'server-stack', mcp: 'puzzle-piece', skills: 'document-text', hats: 'rectangle-stack', apps: 'share', settings: 'adjustments-horizontal', browser: 'computer-desktop', limits: 'clock', worktrees: 'folder', collector: 'server', usage: 'gauge', more: 'ellipsis-horizontal' }

function RecentRow({ row, hats, mixed, current, hint, pinned = false }: { row: SessionSummary; hats: HatItem[] | null; mixed: boolean; current: boolean; hint?: string; pinned?: boolean }) {
  const status = recentStatus(row), name = sessionName(row), hat = hats?.find(h => h.id === row.hat_id)
  const tip = [name.text, hat?.name ?? 'Unknown hat', status.label, row.unseen ? 'Unseen' : '', hint].filter(Boolean).join(' · ')
  return <Link to={sessionPath(row.session_id)} className={'rec' + (pinned ? ' rail-pin' : ' recent-session') + (current ? ' on' : '') + (row.unseen ? ' session-unseen' : '')} aria-current={current ? 'page' : undefined} aria-label={pinned ? name.text : tip} title={tip}>
    <span className="recent-status" role="img" aria-label={status.label} style={{ color: `var(--st-${status.colour}-fg)` }}><Icon name={pinned ? 'bookmark' : status.icon} size={16} /></span>
    {row.unseen && <span className="unseen-dot" role="img" aria-label="Unseen" />}
    <bdi className={'recent-title' + (name.provisional ? ' session-name-provisional' : '')}>{name.text}</bdi>
    {mixed && <HatLetter name={hat?.name ?? '?'} colour={hat?.colour} small />}
    {hint && <kbd>{hint}</kbd>}
  </Link>
}

export default function NavigationRail({ views, current, collapsed, toggle }: { views: readonly View[]; current: View | null; collapsed: boolean; toggle: () => void }) {
  const scope = useSessionScope()
  const usage = useAccountUsage(views.includes('usage') && scope !== null)
  const pinned = [...(scope?.list.all.values() ?? [])].filter(s => s.sidebar_pinned).sort((a, b) => a.created_at.localeCompare(b.created_at) || a.session_id.localeCompare(b.session_id))
  const hosts = scope?.hosts?.filter(h => h.revoked_at == null)
  const inSettings = isSettingsView(current)
  const navigation = (view: View) => {
    const on = (current === view || (view === 'settings' && inSettings)) && !scope?.selectedId
    return <Link key={view} to={PATH[view]} aria-label={LABEL[view]} title={LABEL[view]} className={'nav-item' + (on ? ' on' : '')} aria-current={on ? 'page' : undefined}><Icon name={NAV_ICON[view]} size={18} /><span className="nav-label">{LABEL[view]}</span>{view === 'needs-you' && <WaitingBadge />}{view === 'settings' && <McpBadge />}</Link>
  }
  const recent = sidebarSessions(scope?.recentSessions ?? [])
  const targets = recentSessionTargets(recent)
  // Each hat's waiting count is the server's (redesign 2026-12 §11.6);
  // an older collector's is counted from the attention rows loaded.
  const waiting = scope?.list.counts.hats ? new Map(scope.list.counts.hats) : new Map<string, number>(), shown = new Map<string, number>([['', scope?.list.shown.length ?? 0]])
  if (!scope?.list.counts.hats) for (const row of scope?.attentionRows ?? []) if (!scope?.isAttentionDismissed(row.session_id)) waiting.set(row.hat_id, (waiting.get(row.hat_id) ?? 0) + 1)
  for (const row of scope?.list.shown ?? []) shown.set(row.hat_id, (shown.get(row.hat_id) ?? 0) + 1)
  for (const hat of scope?.hats ?? []) if (!shown.has(hat.id)) shown.set(hat.id, 0)
  // Hat letters beside Recent and Pinned only when the rows span hats.
  const mixed = scope?.hat === '' && new Set([...recent, ...pinned].map(row => row.hat_id)).size > 1
  // The rail's switch goes to the chosen hat's list, from wherever you are.
  // One switch scopes every page; the scope itself returns to the list from a session.
  const showHat = (id: string) => { scope?.chooseHat(id) }
  return <aside className={'rail' + (collapsed ? ' rail-collapsed' : '')} aria-label="Views">
    <div className="rail-h"><Link to="/sessions" className="rail-m" aria-label="Hennery, all sessions"><img src="/favicon.svg" alt="" width={28} height={28} /></Link><CommandEntry compact={collapsed} /></div>
    <div className="rail-top">{inSettings ? views.includes('sessions') && <Link to="/sessions" className="rail-back" aria-label="Back to sessions"><Icon name="arrow-left" size={18} /><span className="nav-label">Back</span></Link>
      : scope && <HatSwitch hats={scope.hats} hat={scope.hat} onHat={showHat} waiting={waiting} sessions={shown} partial={scope.list.hasMore || scope.list.loading} label="Show hat" layout={collapsed ? 'menu' : 'row'} />}</div>
    <nav className="rail-nav" aria-label="Main navigation">
      {railViews(views).map(navigation)}
      {scope && !inSettings && <section className="rail-recent" aria-labelledby="rail-recent-heading">
        <div className="recent-heading nav-section-label"><h2 id="rail-recent-heading" aria-label="Recent sessions">Recent</h2><span title="Jump back to the previous session"><kbd>`</kbd> back</span></div>
        {recent.length === 0 && <p className="recent-empty">Sessions appear as you visit them.</p>}
        {recent.map(row => {
          const index = targets.findIndex(target => target.session_id === row.session_id)
          return <RecentRow key={row.session_id} row={row} hats={scope.hats} mixed={mixed} current={scope.selectedId === row.session_id} hint={index >= 0 ? `${isMac() ? '⌥' : 'Alt+'}${index + 1}` : undefined} />
        })}
      </section>}
      {scope && !inSettings && pinned.length > 0 && <div className="rail-recent rail-pins" role="group" aria-label="Pinned sessions"><div className="nav-section-label">Pinned</div>{pinned.map(session => <RecentRow key={session.session_id} row={session} hats={scope.hats} mixed={mixed} current={scope?.selectedId === session.session_id} pinned />)}</div>}
    </nav>
    <div className="rail-use">{scope && views.includes('usage') && <UsageTiles usage={usage.data} hats={scope.hats} hosts={scope.hosts} hat={scope.hat} />}</div>
    <div className="rail-foot">{scope && <span className="host-fraction" title="Online / owned non-revoked hosts">{hosts ? `${hosts.filter(h => h.connected).length} of ${hosts.length} hosts online` : 'Hosts unknown'}</span>}<button type="button" className="rail-collapse" aria-label={collapsed ? 'Expand navigation' : 'Collapse navigation'} onClick={toggle}><Icon name={collapsed ? 'chevron-double-right' : 'chevron-double-left'} size={18} /></button></div>
  </aside>
}
