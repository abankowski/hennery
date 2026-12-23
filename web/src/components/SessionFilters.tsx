// The session list's bar (redesign 2026-12 §4): the status tabs with the
// server's counts, then the search box, the sort and a Filters popover
// (host, state, grouping, Only unread, Hide closed). A phone opens the
// same filters as a sheet, with the sort inside it.
import { useEffect, useRef, type ReactNode } from 'react'
import { useLocation } from '../router'
import { LIFECYCLES } from '../store/sessionList'
import { LIST_TABS, STATUS_LABEL, matchesStatus, type ListTab } from '../lib/status'
import { SEARCH_MAX_CHARS, useSessionScope } from './SessionScope'
import SessionGroupingControls from './SessionGroupingControls'
import { Icon } from './ui'

export const SORTS = [['attention', 'Needs you first'], ['activity', 'Last activity'], ['started', 'Started']] as const

/** The status tabs: All, then each state with the server's count (the
 *  loaded rows' when an older collector sends none). */
export function StatusTabs() {
  const scope = useSessionScope()
  if (!scope) return null
  const { list, status, setStatus } = scope
  const count = (tab: ListTab): number | undefined => {
    if (tab === 'all') return undefined
    if (tab === 'attention') return list.counts.waiting
    if (list.counts.tabs) return list.counts.tabs[tab]
    return list.shown.filter(s => matchesStatus(s, tab)).length
  }
  return <div className="ui-tabs s-tabs" role="group" aria-label="Status">{LIST_TABS.map(tab => {
    const n = count(tab)
    return <button type="button" key={tab} className="ui-tab" aria-pressed={status === tab} disabled={list.searching} onClick={() => setStatus(tab)}>{STATUS_LABEL[tab]}{n !== undefined && n > 0 && <>{' '}<span className={'ui-count' + (tab === 'attention' ? ' ui-count-wait' : '')}>{n}{list.hasMore && !list.counts.tabs && tab !== 'attention' ? '+' : ''}</span></>}</button>
  })}</div>
}

export function SortSelect() {
  const scope = useSessionScope()
  if (!scope) return null
  return <select className="ui-select s-sort" aria-label="Sort" value={scope.sort} onChange={e => scope.setSort(e.target.value as typeof scope.sort)}>{SORTS.map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select>
}

export function SearchBox() {
  const scope = useSessionScope(), searchRef = useRef<HTMLInputElement>(null)
  const { search } = useLocation()
  useEffect(() => { if (new URLSearchParams(search).has('search')) searchRef.current?.focus() }, [search])
  if (!scope) return null
  return <label className="ui-search s-search"><Icon name="magnifying-glass" size={16} /><input ref={searchRef} className="text-input" type="search" aria-label="Search sessions" placeholder="Title, folder, branch or ID" value={scope.query} onChange={e => scope.setQuery(e.target.value)} maxLength={SEARCH_MAX_CHARS} /></label>
}

/** The Filters popover's (or sheet's) fields. `sort` adds the sort, for
 *  the phone's sheet. `count`: how many rows the filters leave. */
export function FilterPanel({ sort = false, count }: { sort?: boolean; count: number }) {
  const scope = useSessionScope()
  if (!scope) return null
  const { list, hideClosed, setHideClosed, onlyUnread, setOnlyUnread, lifecycle, setLifecycle, host, setHost, hosts } = scope
  const active = !!host || !!lifecycle || onlyUnread || !hideClosed
  const clear = () => { setHost(''); setLifecycle(''); setOnlyUnread(false); setHideClosed(true) }
  return <div className="fpop-fields">
    {sort && <div className="field"><label className="field-label" htmlFor="f-sort">Sort</label><SortSelect /></div>}
    <div className="field"><label className="field-label" htmlFor="f-host">Host</label><select id="f-host" className="ui-select" aria-label="Host" value={host} onChange={e => setHost(e.target.value)} disabled={list.searching}><option value="">All hosts</option>{hosts?.filter(h => h.revoked_at == null).map(h => <option key={h.host_id} value={h.host_id}>{h.name}</option>)}</select></div>
    <div className="field"><label className="field-label" htmlFor="f-state">State</label><select id="f-state" className="ui-select" aria-label="Lifecycle" value={lifecycle} disabled={list.searching} onChange={e => setLifecycle(e.target.value)}><option value="">Any</option>{LIFECYCLES.map(value => <option key={value} value={value}>{value[0].toUpperCase() + value.slice(1)}</option>)}</select></div>
    <SessionGroupingControls />
    <div className="ui-row fpop-switch"><div className="ui-row-text"><span className="ui-row-title">Only unread</span></div><div className="ui-row-end"><input type="checkbox" role="switch" className="plain-switch" aria-label="Only unread" checked={onlyUnread} disabled={list.searching} onChange={e => setOnlyUnread(e.target.checked)} /></div></div>
    <div className="ui-row fpop-switch"><div className="ui-row-text"><span className="ui-row-title">Hide closed</span></div><div className="ui-row-end"><input type="checkbox" role="switch" className="plain-switch" aria-label="Hide closed" checked={hideClosed} disabled={list.searching} onChange={e => setHideClosed(e.target.checked)} /></div></div>
    <footer><button type="button" className="btn btn-ghost btn-sm" disabled={!active} onClick={clear}>Clear</button><span role="status">{count} {count === 1 ? 'session' : 'sessions'}{list.hasMore ? ' shown' : ''}</span></footer>
    {list.searching && <p className="list-note">Searching every session in this hat.</p>}
  </div>
}

/** The Filters button and its popover (desktop): a non-modal dialog that
 *  closes on Escape, on a click outside and on the button. */
export function FilterPopover({ open, onOpen, children }: { open: boolean; onOpen: (open: boolean) => void; children: ReactNode }) {
  const root = useRef<HTMLDivElement>(null)
  const scope = useSessionScope()
  useEffect(() => {
    if (!open) return
    const away = (event: MouseEvent) => { if (!root.current?.contains(event.target as Node)) onOpen(false) }
    const key = (event: KeyboardEvent) => { if (event.key === 'Escape') { onOpen(false); root.current?.querySelector('button')?.focus() } }
    document.addEventListener('mousedown', away)
    document.addEventListener('keydown', key)
    return () => { document.removeEventListener('mousedown', away); document.removeEventListener('keydown', key) }
  }, [open, onOpen])
  const active = scope ? [scope.host, scope.lifecycle, scope.onlyUnread, !scope.hideClosed].filter(Boolean).length : 0
  return <div className="fpop-root" ref={root}>
    <button type="button" className={'btn btn-secondary filter-trigger' + (active ? ' on' : '')} aria-expanded={open} aria-haspopup="dialog" onClick={() => onOpen(!open)}><Icon name="adjustments-horizontal" size={16} />Filters{active > 0 && <span className="ui-count">{active}</span>}</button>
    {open && <div className="fpop" role="dialog" aria-label="Filters">{children}</div>}
  </div>
}

/** The bar's tool row: search, sort, Filters. */
export default function SessionFilters({ open, onOpen, count, phone = false, trigger = true }: { open: boolean; onOpen: (open: boolean) => void; count: number; phone?: boolean; /** Whether the row holds the Filters button; a phone's header holds it instead. */ trigger?: boolean }) {
  const scope = useSessionScope()
  if (!scope) return null
  return <div className="s-tools">
    <SearchBox />
    {!phone && <SortSelect />}
    {phone ? trigger && <button type="button" className="btn btn-secondary filter-trigger" aria-expanded={open} onClick={() => onOpen(!open)}><Icon name="adjustments-horizontal" size={16} />Filters</button>
      : <FilterPopover open={open} onOpen={onOpen}><FilterPanel count={count} /></FilterPopover>}
  </div>
}
