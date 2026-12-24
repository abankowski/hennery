// The Jump to palette (redesign 2026-12 §4, board Palette). Empty, it offers
// what needs you, the places you were, and the first actions. Typed, it
// searches every session on the server, then the app's pages ("Go to",
// Settings pages included) and its actions. A session row carries the
// list's state glyph, its hat and when it last changed; the host is added
// only where two rows would otherwise read the same.
import { useSessionNames } from './SessionNames'
import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import type { AppActionId, AppActions } from '../app-actions'
import { useClient } from '../app-client'
import { summaries } from '../api/view'
import { messageOf } from '../api/errors'
import type { SessionSummary } from '../generated/view'
import { commandHint, matchSpans, recentSessions, registeredCommands } from '../lib/commands'
import { needsOperator, statusOf } from '../lib/status'
import { relTime } from '../lib/time'
import { isAgentView, LABEL, SETTINGS_VIEWS, type View } from '../lib/views'
import { match, navigate, useLocation } from '../router'
import { useMediaQuery } from '../hooks/useMediaQuery'
import { restoreCommandFocus } from '../hooks/useShortcuts'
import { StatusIcon } from './StatusIcon'
import { Icon, Keycap, useModalLayer, type IconName } from './ui'

interface SearchState { key: string; rows: SessionSummary[]; cursor?: string; loading: boolean; error?: string }
interface Result { id: string; label: string; provisional: boolean; unseen: boolean; hint: string; detail: string; meta: string; icon: ReactNode; run: () => void }
const PAGE_ICON: Partial<Record<View, IconName>> = { 'needs-you': 'hand-raised', work: 'list-bullet', sessions: 'chat-bubble-left-right', hosts: 'server-stack', mcp: 'puzzle-piece', skills: 'light-bulb', hats: 'rectangle-stack', claude: 'command-line', codex: 'code-bracket', grok: 'cpu-chip', apps: 'share', settings: 'adjustments-horizontal', browser: 'computer-desktop', limits: 'clock', worktrees: 'code-bracket', collector: 'server' }
const ACTION_ICON: Partial<Record<AppActionId, IconName>> = { 'add-host': 'server-stack', 'new-session': 'plus-circle', 'rename-session': 'pencil' }
/** A page's name in Go to: the Settings pages read "Settings, session limits". */
export function pageLabel(view: View): string {
  const label = LABEL[view]
  if (view === 'settings' || !SETTINGS_VIEWS.includes(view)) return label
  // A proper name (an agent's, an initialism) keeps its capital.
  return `Settings, ${isAgentView(view) || /^[A-Z]{2}/.test(label) ? label : label[0].toLowerCase() + label.slice(1)}`
}
/** "Acme, now": the hat, the host where two rows would otherwise be alike, and the time. */
function whenLabel(iso: string, now: number) { return relTime(iso, now).replace(/^just now$/, 'now').replace(/ ago$/, '') }

export default function CommandPalette({ actions, loaded, close, help }: {
  actions: AppActions; loaded: ReadonlyMap<string, SessionSummary>; close: () => void; help?: () => void
}) {
  const { pathname } = useLocation()
  const desktop = useMediaQuery('(min-width: 768px)')
  const client = useClient(), dialog = useRef<HTMLDivElement>(null), input = useRef<HTMLInputElement>(null), list = useRef<HTMLDivElement>(null)
  const { trap, holdFocus } = useModalLayer(dialog)
  const [query, setQuery] = useState(''), [selected, select] = useState<number | null>(null), [attempt, retry] = useState(0), [cut, setCut] = useState(false)
  const context = actions.context()
  const hat = (context.scopeHatId ?? context.hatId) || undefined, q = query.trim(), key = JSON.stringify([hat, q])
  const generation = useRef(0), controller = useRef<AbortController | null>(null)
  const [search, setSearch] = useState<SearchState>({ key: '', rows: [], loading: false })
  const listId = useId()
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null
    input.current?.focus()
    return () => restoreCommandFocus(before)
  }, [])
  useEffect(() => {
    const current = ++generation.current
    const abort = new AbortController(); controller.current = abort
    if (!q) return () => abort.abort()
    setSearch({ key, rows: [], loading: true })
    const timer = setTimeout(() => {
      summaries(client, { q, hat, limit: 30 }, abort.signal).then(page => {
        if (!abort.signal.aborted && current === generation.current) setSearch({ key, rows: page.sessions, cursor: page.next_cursor, loading: false })
      }, error => {
        if (!abort.signal.aborted && current === generation.current) setSearch({ key, rows: [], loading: false, error: messageOf(error) })
      })
    }, 250)
    return () => { clearTimeout(timer); abort.abort() }
  }, [client, key, q, hat, attempt])
  const current = search.key === key ? search : undefined
  const more = () => {
    if (!current?.cursor || current.loading) return
    const epoch = generation.current, abort = controller.current!
    setSearch({ ...current, loading: true, error: undefined })
    summaries(client, { q, hat, limit: 30, cursor: current.cursor }, abort.signal).then(page => {
      if (!abort.signal.aborted && epoch === generation.current) setSearch({ key, rows: [...current.rows, ...page.sessions], cursor: page.next_cursor, loading: false })
    }, error => {
      if (!abort.signal.aborted && epoch === generation.current) setSearch({ ...current, loading: false, error: messageOf(error) })
    })
  }
  const merged = new Map(loaded)
  const serverMatches = new Set<string>()
  if (q) for (const row of current?.rows ?? []) {
    serverMatches.add(row.session_id)
    const held = merged.get(row.session_id)
    // Match the list store's page/stream reconciliation: a page must be
    // strictly newer; the shared stream wins ties (including a hat change).
    if (!held || row.last_event_at > held.last_event_at) merged.set(row.session_id, row)
  }
  const visits = (context.recentSessions ?? []).filter(row => !hat || row.hat_id === hat)
  for (const row of visits) {
    const held = merged.get(row.session_id)
    if (!held || row.last_event_at > held.last_event_at) merged.set(row.session_id, row)
  }
  const names = useSessionNames([...merged.values()])
  for (const row of merged.values()) if (!row.title && names(row).text.toLocaleLowerCase().includes(q.toLocaleLowerCase())) serverMatches.add(row.session_id)
  const rows = recentSessions(merged.values(), q, hat, serverMatches)
  const run = (action: () => void) => { close(); requestAnimationFrame(action) }
  const route = match(pathname)
  const previous = visits.filter(row => row.session_id !== (route.name === 'session' ? route.id : null))
    .filter((row, index) => index < 5 || row.session_id === context.previousSessionId)
  const recentIds = new Set(previous.map(row => row.session_id))
  const needing = rows.filter(row => needsOperator(row) && !recentIds.has(row.session_id))
  // Two rows with one name in one hat: the host tells them apart.
  const alike = new Map<string, number>()
  for (const row of q ? rows : [...needing, ...previous]) { const k = `${names(row, row.session_id).text}\0${row.hat_id}`; alike.set(k, (alike.get(k) ?? 0) + 1) }
  const now = Date.now()
  const sessionResult = (row: SessionSummary): Result => {
    const label = names(row, row.session_id).text
    const host = (alike.get(`${label}\0${row.hat_id}`) ?? 0) > 1 ? context.hosts?.find(host => host.host_id === row.host_id)?.name : undefined
    return {
      id: `session:${row.session_id}`, label, provisional: names(row).provisional,
      unseen: !!row.unseen, hint: '', detail: [row.cwd, row.git_branch].filter(Boolean).join(' · '),
      meta: [context.hats?.find(hat => hat.id === row.hat_id)?.name, host, whenLabel(row.last_event_at, now)].filter(Boolean).join(', '),
      icon: <StatusIcon status={statusOf(row)} />,
      run: () => navigate(`/sessions/${encodeURIComponent(row.session_id)}`),
    }
  }
  const primary = new Set(['new-session', 'rename-session', 'add-host'])
  const isPage = (id: AppActionId) => id.startsWith('open-') && id !== 'open-commands'
  const commands = registeredCommands(actions, desktop)
    .map(action => ({ ...action, label: isPage(action.id) ? pageLabel(action.id.slice(5) as View) : action.label }))
    // A Settings page is found by its own name: "limits" finds "Settings, session limits"; "sett" the Settings page alone.
    .filter(action => q ? (isPage(action.id) && action.id !== 'open-settings' ? LABEL[action.id.slice(5) as View] : action.label).toLocaleLowerCase().includes(q.toLocaleLowerCase()) : primary.has(action.id))
  const actionResult = (action: { id: AppActionId; label: string }): Result => ({
    id: `action:${action.id}`, label: action.label, hint: commandHint(action.id, route.name, desktop), detail: '', meta: '', provisional: false, unseen: false,
    icon: <Icon name={(isPage(action.id) ? PAGE_ICON[action.id.slice(5) as View] : ACTION_ICON[action.id]) ?? 'arrow-right'} size={16} />,
    run: () => { actions.dispatch(action.id) },
  })
  const groups: { label: string; results: Result[] }[] = q ? [
    { label: 'Sessions', results: rows.map(sessionResult) },
    { label: 'Go to', results: commands.filter(action => isPage(action.id)).map(actionResult) },
    { label: 'Actions', results: commands.filter(action => !isPage(action.id)).map(actionResult) },
  ] : [
    { label: 'Needs you', results: needing.map(sessionResult) },
    { label: 'Recent', results: previous.map(row => ({ ...sessionResult(row), hint: row.session_id === context.previousSessionId ? '↵' : '' })) },
    { label: 'Actions', results: commands.map(actionResult) },
  ]
  const results = groups.flatMap(group => group.results)
  const preferred = results.findIndex(result => result.id === `session:${context.previousSessionId}`)
  const active = Math.min(selected ?? Math.max(0, preferred), results.length - 1)
  const activeId = results[active]?.id
  useEffect(() => { document.getElementById(`${listId}-${active}`)?.scrollIntoView?.({ block: 'nearest' }) }, [active, activeId, listId])
  // The fade at the foot of the list shows only where a row is cut by it.
  const measure = () => { const el = list.current; if (el) setCut(el.scrollHeight - el.scrollTop - el.clientHeight > 1) }
  useEffect(measure)
  const choose = (index: number) => { if (results[index]) run(results[index].run) }
  const status = !q ? '' : current?.loading || !current ? 'Searching sessions…' : current.error ? 'Search unavailable. Loaded matches are still shown.' : current.cursor ? 'More matching sessions are available.' : 'Session search complete.'
  let offset = 0
  return <div className="command-overlay" onMouseDown={holdFocus}>
    <div className="command-dialog" ref={dialog} role="dialog" aria-modal="true" aria-label="Command palette" tabIndex={-1} onKeyDown={event => {
      // Let Escape cancel native IME composition without dismissing its draft.
      if (event.nativeEvent.isComposing || event.keyCode === 229) return
      trap(event, close)
    }}>
      <div className="command-search"><Icon name="magnifying-glass" size={20} />
        <input ref={input} role="combobox" aria-label="Jump to a session or command" placeholder="Jump to a session, or type a command…" aria-autocomplete="list" aria-expanded="true" aria-controls={listId} aria-activedescendant={active >= 0 ? `${listId}-${active}` : undefined} value={query} onChange={event => { setQuery(event.target.value); select(0) }} onKeyDown={event => {
          if (event.nativeEvent.isComposing || event.keyCode === 229) return
          if (['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter'].includes(event.key)) {
            event.preventDefault()
            if (event.key === 'Enter') choose(active)
            else if (event.key === 'Home') select(0)
            else if (event.key === 'End') select(Math.max(0, results.length - 1))
            else select(Math.max(0, Math.min(results.length - 1, active + (event.key === 'ArrowDown' ? 1 : -1))))
          }
        }} />
        <button type="button" className="command-close" aria-label="Close command palette" onClick={close}><Icon name="x-mark" size={18} /><Keycap>Esc</Keycap></button>
      </div>
      <div className="command-list" data-cut={cut}>
        <div className="command-results" id={listId} role="listbox" aria-label="Sessions and actions" ref={list} onScroll={measure}>
          {groups.map(group => {
            const start = offset; offset += group.results.length
            return group.results.length > 0 && <div role="group" aria-label={group.label} key={group.label}><div className="command-group" aria-hidden="true">{group.label}</div>{group.results.map((result, index) => <div role="option" aria-label={[result.label, result.detail].filter(Boolean).join(' ')} id={`${listId}-${start + index}`} aria-selected={active === start + index} className={'command-option' + (result.unseen ? ' session-unseen' : '')} key={result.id} onMouseDown={event => event.preventDefault()} onClick={() => choose(start + index)}>
              {result.icon}
              {result.unseen && <span className="unseen-dot" role="img" aria-label="Unseen" />}<span className={'command-label' + (result.provisional ? ' session-name-provisional' : '')}><bdi>{matchSpans(result.label, q).map((span, at) => span.hit ? <b key={at}>{span.text}</b> : span.text)}</bdi></span>{result.meta && <small className="command-meta"><bdi>{result.meta}</bdi></small>}{result.hint && <Keycap>{result.hint}</Keycap>}
            </div>)}</div>
          })}
        </div>
      </div>
      {results.length === 0 && <p className="command-note">{q ? 'No matches in the sessions loaded so far.' : 'Type to search sessions, pages and actions.'}</p>}
      <p className={'command-note' + (status === 'Session search complete.' ? ' sr-only' : '')} role="status">{status}</p>
      {q && current?.error && <p className="command-note" role="alert"><bdi>{current.error}</bdi><button type="button" className="btn btn-ghost" onClick={() => retry(n => n + 1)}>Retry search</button></p>}
      {q && current?.cursor && <button type="button" className="btn btn-ghost command-more" disabled={current.loading} onClick={more}>Load more matches</button>}
      <footer className="command-footer"><span><Keycap>↑</Keycap><Keycap>↓</Keycap> choose</span><span><Keycap>↵</Keycap> open</span>{help && <button type="button" className="command-help" aria-label="All keyboard shortcuts" onClick={help}><Keycap>?</Keycap> all shortcuts</button>}</footer>
    </div>
  </div>
}
