// The session list, fed by the list stream (plan 4c decision 5).
//
// - Seeded from the first page of `GET /api/view/sessions` for the
//   filters' query; further pages by `next_cursor` (`loadMore`).
// - The list stream resumes from the FIRST page's anchor only: a later
//   page never moves it.
// - `session_upsert`, `session_removed` and `waiting_changed` change the
//   store and nothing else: no event ever refetches (F-4). A repeated
//   `session_removed` (the server may send one twice) is a keyed delete,
//   so harmless. `remove(id)` is the same delete, for a session the view
//   found gone (deleted from here, or its page or stream answered 404).
// - The stream is opened with the query's hat (never an empty one): it
//   scopes `waiting_changed`'s count only. A new hat is a new query, so a
//   new page and a new stream.
// - A resync (`resync_required`, or a message that does not parse): close
//   the stream at once, refetch the first page with the current query,
//   replace the store and reopen from the new anchor. A resync that
//   follows another waits first, longer each time (`ResyncBackoff`).
// - A change of the query (hat, lifecycle filter, Hide closed, search)
//   starts over the same way.
import { useEffect, useMemo, useRef, useSyncExternalStore } from 'react'
import { useClient } from '../app-client'
import type { Client } from '../api/client'
import { ApiFailure, Unauthenticated, messageOf } from '../api/errors'
import { openStream, type Stream, type StreamEvent, type StreamState } from '../api/sse'
import { anchorOf, listStreamPath, summaries, type SummaryQuery } from '../api/view'
import type { ListCounts, SessionSummary } from '../generated/view'
import {
  EMPTY_LIST,
  isFirstPage,
  isSummary,
  isWaitingCount,
  listCountsOf,
  hatsWaitingOf,
  listReducer,
  searching,
  serverQuery,
  shownOf,
  carryWaiting,
  waitingCount,
  waitingIds,
  type ListAction,
  type ListFilters,
  type ListState,
} from './sessionList'
import { ResyncBackoff, type Timing } from './useSessionItems'
import { forgetVisitedSession } from '../lib/sessionHistory'

const DEFAULT_TIMING: Timing = {
  retryMs: (attempt) => Math.min(1000 * 2 ** attempt, 30000),
  resyncedMs: 3000,
  settleMs: 30000,
  // The list has no index to wait for.
  probeMs: () => undefined,
}

export interface SessionListSnapshot {
  store: ListState
  loading: boolean
  loadingMore: boolean
  error: string | null
  stream: StreamState
  resynced: boolean
}

const INITIAL: SessionListSnapshot = {
  store: EMPTY_LIST,
  loading: true,
  loadingMore: false,
  error: null,
  stream: 'connecting',
  resynced: false,
}

function parse(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return undefined
  }
}

export class SessionListController {
  private snapshot: SessionListSnapshot = INITIAL
  private readonly listeners = new Set<() => void>()
  private run = 0
  private generation = 0
  private stream: Stream | null = null
  private attempt = 0
  private retryTimer: ReturnType<typeof setTimeout> | undefined
  private resyncedTimer: ReturnType<typeof setTimeout> | undefined
  private readonly client: Client
  private query: SummaryQuery
  private search: boolean
  private abort = new AbortController()
  private known = new Map<string, SessionSummary>()
  queryKey = ''
  knownSummaries = () => this.known
  private readonly timing: Timing
  private readonly backoff: ResyncBackoff

  constructor(client: Client, query: SummaryQuery, timing: Partial<Timing> = {}) {
    this.client = client
    this.query = query
    this.search = query.q !== undefined && query.q !== ''
    this.timing = { ...DEFAULT_TIMING, ...timing }
    this.backoff = new ResyncBackoff(this.timing)
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => this.listeners.delete(listener)
  }

  getSnapshot = (): SessionListSnapshot => this.snapshot

  start(query: SummaryQuery = this.query, key = JSON.stringify(query)): void {
    this.stop()
    this.query = query
    this.queryKey = key
    this.search = !!query.q
    this.abort = new AbortController()
    this.snapshot = INITIAL
    this.attempt = 0
    this.backoff.reset()
    this.notify()
    void this.load(this.run, false)
  }

  stop(): void {
    this.run++
    this.abort.abort()
    this.closeStream()
    clearTimeout(this.retryTimer)
    clearTimeout(this.resyncedTimer)
  }

  /** Drop session `id`, as a `session_removed` does. */
  remove = (id: string): void => this.apply({ type: 'removed', id })

  /** The next page, by `next_cursor`. */
  loadMore = async (): Promise<void> => {
    const cursor = this.snapshot.store.nextCursor
    if (cursor === undefined || this.snapshot.loadingMore) return
    const run = this.run
    const generation = this.generation
    this.update({ loadingMore: true, error: null })
    try {
      const page = await summaries(this.client, { ...this.query, cursor }, this.abort.signal)
      if (run !== this.run || generation !== this.generation) return
      this.apply({ type: 'more', page })
    } catch (err) {
      if (run !== this.run || generation !== this.generation) return
      if (!(err instanceof Unauthenticated)) this.update({ error: messageOf(err) })
    } finally {
      if (run === this.run) this.update({ loadingMore: false })
    }
  }

  private notify(): void {
    for (const listener of this.listeners) listener()
  }

  private update(patch: Partial<SessionListSnapshot>): void {
    this.snapshot = { ...this.snapshot, ...patch }
    this.notify()
  }

  private apply(action: ListAction): void {
    const store = listReducer(this.snapshot.store, action)
    const known = new Map(this.known)
    for (const [id, summary] of store.all) known.set(id, summary)
    if (action.type === 'removed') { known.delete(action.id); forgetVisitedSession(action.id) }
    this.known = known
    if (store !== this.snapshot.store) this.update({ store })
  }

  private closeStream(): void {
    this.stream?.close()
    this.stream = null
  }

  private async load(run: number, resync: boolean): Promise<void> {
    try {
      const page = await summaries(this.client, this.query, this.abort.signal)
      if (run !== this.run) return
      if (!isFirstPage(page)) throw new Error('The session list could not be read.')
      this.generation++
      // Summaries from the previous query bridge only the in-flight read.
      // Its new anchor skips changes excluded from this baseline, so retained
      // rows must not outrank fresh per-session detail after acceptance.
      this.known = new Map((page.sidebar_pins ?? []).filter(isSummary).map(row => [row.session_id, row]))
      this.attempt = 0
      this.apply({ type: 'first', page, search: this.search })
      this.update({
        loading: false,
        error: null,
        resynced: resync || this.snapshot.resynced,
      })
      if (resync) {
        clearTimeout(this.resyncedTimer)
        this.resyncedTimer = setTimeout(() => this.update({ resynced: false }), this.timing.resyncedMs)
      }
      this.open(anchorOf(page))
    } catch (err) {
      if (run !== this.run) return
      if (err instanceof Unauthenticated) return this.update({ stream: 'closed' })
      if (err instanceof ApiFailure && err.status >= 400 && err.status < 500) {
        return this.update({ error: messageOf(err), loading: false, stream: 'closed' })
      }
      this.update({ error: messageOf(err), stream: 'reconnecting' })
      this.retryTimer = setTimeout(() => void this.load(run, resync), this.timing.retryMs(this.attempt++))
    }
  }

  private open(anchor: string): void {
    // One stream at a time, whatever opened the one before.
    this.closeStream()
    this.stream = openStream(this.client, listStreamPath(this.query.hat), {
      lastEventId: anchor,
      // Nothing comes after `close()`: the helper drops it.
      onState: (stream) => {
        if (stream === 'open') this.backoff.opened()
        this.update({ stream })
      },
      onEvent: (event) => this.onEvent(event),
      onResync: () => this.resync(),
      onError: (status) => this.update({ error: `The session list’s updates stopped (${status}).`, stream: 'closed' }),
    })
  }

  private onEvent(event: StreamEvent): void {
    switch (event.event) {
      case 'session_upsert': {
        const summary = parse(event.data)
        if (!isSummary(summary)) return this.resync()
        return this.apply({ type: 'upsert', summary })
      }
      case 'session_removed': {
        const removed = parse(event.data) as { session_id?: unknown } | undefined
        if (!removed || typeof removed !== 'object' || typeof removed.session_id !== 'string') return this.resync()
        return this.apply({ type: 'removed', id: removed.session_id })
      }
      case 'waiting_changed': {
        const changed = parse(event.data) as { count?: unknown; counts?: unknown; hats_waiting?: unknown } | undefined
        if (!changed || typeof changed !== 'object' || !isWaitingCount(changed.count)) return this.resync()
        return this.apply({ type: 'waiting', count: changed.count, counts: listCountsOf(changed.counts), hatsWaiting: hatsWaitingOf(changed.hats_waiting) })
      }
      default:
        return
    }
  }

  /** A new run, as in the items' store: a further page, a refetch or a
   *  wait in flight is dropped, and "load more" is free again. The refetch
   *  waits as `ResyncBackoff` says. */
  private resync(): void {
    this.run++
    this.abort.abort()
    this.abort = new AbortController()
    this.closeStream()
    clearTimeout(this.retryTimer)
    this.update({ stream: 'reconnecting', loadingMore: false })
    const run = this.run
    const wait = this.backoff.next()
    if (wait === 0) void this.load(run, true)
    // `stop` and the next resync clear it, and bump the run.
    else this.retryTimer = setTimeout(() => void this.load(run, true), wait)
  }
}

export interface SessionList extends Omit<SessionListSnapshot, 'store'> {
  /** Current baseline/upserts by id; prior rows survive only while loading. */
  all: ReadonlyMap<string, SessionSummary>
  /** What the list shows, in order. */
  shown: SessionSummary[]
  /** `waiting`: the hat's sessions needing operator attention, including
   *  status-only reports: the tab title's and the header badge's number.
   *  `tabs`: the server's counts for the list's tabs, within the hat;
   *  `hats`: its count of sessions waiting per hat id. Both are absent
   *  from an older collector, and then the rows are counted. */
  counts: { waiting: number; tabs?: ListCounts; hats?: ReadonlyMap<string, number> }
  /** More pages exist. */
  hasMore: boolean
  loadMore: () => Promise<void>
  /** Drop a session the view found gone (a keyed delete). */
  remove: (id: string) => void
  searching: boolean
  /** The server query, as a key: a new one is a new list (its pages start
   *  over), whatever filter changed. */
  queryKey: string
}

export function useSessionList(filters: ListFilters, timing?: Partial<Timing>): SessionList {
  const client = useClient()
  const query = serverQuery(filters)
  const key = JSON.stringify({ scope: filters.pageScope ?? 'overview', query })
  const timingRef = useRef(timing)
  // A new query starts over; a new object with the same query does not.
  const controller = useMemo(() => new SessionListController(client, query, timingRef.current), [client])
  useEffect(() => {
    controller.start(query, key)
    return () => controller.stop()
  }, [controller, key])
  const currentSnapshot = useSyncExternalStore(controller.subscribe, controller.getSnapshot)
  const snapshot = controller.queryKey === key ? currentSnapshot : INITIAL
  const { store, ...rest } = snapshot
  const { hat, lifecycle, hideClosed, q } = filters
  const shown = useMemo(
    () => shownOf(store, { hat, lifecycle, hideClosed, q }),
      [store, hat, hideClosed, q, lifecycle?.join(',')],
  )
  // The hat's waiting count, never the query's (see `waitingCount`):
  // - the server's, once a page of this query is loaded: it is the hat's
  //   whatever the query; while a new query's page loads, the hat's last
  //   server count holds (never another hat's);
  // - THE FALLBACK, when the page had no `waiting`: counted from the hat's
  //   unfiltered list once it is loaded, and carried, with the summaries
  //   received since, while a search or a lifecycle filter is set or while
  //   the unfiltered list loads again (the security review's A4).
  // A query whose first page was refused (a 4xx: a search over 200
  // characters, or with a control character) never loads one: its store
  // stays `EMPTY_LIST`, the same object, as no stream opens without a page
  // (an `epoch` of '' would not tell, a server may send one). It is held
  // like a page still loading, so the count does not fall to 0. Neither
  // `store.waiting === undefined` (a page with no count is counted, not
  // held) nor `error` (a failed further page sets it while a page is held)
  // tells it.
  const unfiltered = !searching(filters) && !(lifecycle && lifecycle.length > 0)
  const held = useRef<{ hat: string | null; ids: ReadonlySet<string>; server?: number }>({ hat: null, ids: new Set() })
  const waiting = useMemo(() => {
    const scope = hat ?? null
    const before = held.current.hat === scope ? held.current : { hat: scope, ids: new Set<string>() }
    const unloaded = snapshot.loading || store === EMPTY_LIST
    if (!unloaded && store.waiting !== undefined) {
      held.current = { hat: scope, ids: before.ids, server: store.waiting }
      return waitingCount(store, hat)
    }
    if (unloaded && before.server !== undefined) return before.server
    const ids = unfiltered && !unloaded ? waitingIds(store, hat) : carryWaiting(before.ids, store, hat)
    held.current = { hat: scope, ids }
    return ids.size
  }, [store, hat, unfiltered, snapshot.loading])
  const counts = useMemo(() => ({ waiting, tabs: store.counts, hats: store.hatsWaiting }), [waiting, store.counts, store.hatsWaiting])
  return {
    ...rest,
    all: controller.knownSummaries(),
    shown,
    counts,
    hasMore: store.nextCursor !== undefined,
    loadMore: controller.loadMore,
    remove: controller.remove,
    searching: searching(filters),
    queryKey: key,
  }
}
