import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import type { McpSourceSnapshot, SessionDetail } from '../generated/protocol'
import type { EntryPage, Item, ItemPage, SessionSummary } from '../generated/view'
import { hat } from '../test-fixtures'
import { json, liveStream, routed, type Call, type LiveStream } from '../test-stream'
import { deferred } from '../test-locks'
import SessionView, { TAIL } from './Session'

const ID = 's1'
const PAGE = '/api/view/sessions/s1'
const STREAM = '/api/stream/view/sessions/s1'
const DETAIL = '/api/sessions/s1'
const FAST = { retryMs: () => 5, resyncedMs: 300 }

function message(id: string, turn: string, text = id): Item {
  return { id, version: 1, first_event_id: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: turn, kind: 'message', text } as Item
}

function page(items: Item[], older = false, revision = 10): ItemPage {
  return { items, older, epoch: 'e1', revision }
}

function detail(agent: string, patch: Partial<SessionDetail> = {}): SessionDetail {
  return {
    session_id: ID,
    host_id: 'h1',
    agent,
    cwd: '/srv/work/project',
    hat_id: 'hat1',
    lifecycle: 'active',
    activity: 'idle',
    presumed_parked: false,
    created_at: '2026-10-02T09:00:00.000Z',
    last_event_at: '2026-10-02T10:00:00.000Z',
    pending: [],
    ...patch,
  } as SessionDetail
}

type Answer = Response | Promise<Response>

/** A server for one session. `pages` are served in turn (the last repeats);
 *  `older` by `before_turn`. */
function server(opts: {
  pages: (() => Answer)[]
  older?: Record<string, () => Answer>
  /** Pages by entries (`?entries=`); none: the index is unavailable, and
   *  the session is read by turns. */
  entries?: (url: URL) => Answer
  detail?: () => Answer
  leftovers?: () => Answer
  resume?: () => Answer
  hats?: () => Answer
}) {
  const streams: LiveStream[] = []
  const pages = [...opts.pages]
  const t = routed((call: Call) => {
    const url = new URL(call.path, 'http://h')
    if (url.pathname === PAGE) {
      if (url.searchParams.has('entries')) return opts.entries?.(url) ?? json({ code: 'index_unavailable', message: 'no index' }, 503)
      const before = url.searchParams.get('before_turn')
      if (before !== null) return opts.older?.[before]?.() ?? json({ code: 'x', message: 'x' }, 500)
      return (pages.length > 1 ? pages.shift()! : pages[0])()
    }
    if (url.pathname === STREAM) {
      const live = liveStream()
      streams.push(live)
      return live.response
    }
    if (url.pathname === PAGE + '/read') return new Response(null, { status: 204 })
    if (url.pathname === DETAIL) return opts.detail?.() ?? json(detail('claude'))
    if (url.pathname === `${DETAIL}/leftovers`) return opts.leftovers?.() ?? json({ code: 'not_found', message: 'no' }, 404)
    if (url.pathname === DETAIL + '/resume') return opts.resume?.() ?? json({ session_id: ID, lifecycle: 'active' }, 202)
    if (url.pathname === `${DETAIL}/catalog`) return json({ session_id: ID, config_options: [], commands: [] })
    if (url.pathname === '/api/hosts') return json([{ host_id: 'h1', name: 'build-box' }])
    if (url.pathname === '/api/hats') return opts.hats?.() ?? json({ code: 'not_found', message: 'no' }, 404)
    return json({ code: 'not_found', message: 'no' }, 404)
  })
  /** The calls to `path`, the pages by entries left out (`entriesOf`). */
  const of = (path: string) => t.calls.filter((c) => { const u = new URL(c.path, 'http://h'); return u.pathname === path && !u.searchParams.has('entries') })
  const entriesOf = () => t.calls.filter((c) => { const u = new URL(c.path, 'http://h'); return u.pathname === PAGE && u.searchParams.has('entries') }).map(c => new URL(c.path, 'http://h'))
  return { ...t, streams, of, entriesOf }
}

// jsdom lays nothing out: the transcript's height is 100 px per row, its
// window 300 px, and its scroll position is held and clamped as a browser
// would.
const ROW = 100
const VIEW = 300
const tops = new WeakMap<Element, number>()
function isScroller(el: Element) {
  return el.classList.contains('transcript')
}
function heightOf(el: Element) {
  return el.querySelectorAll('.msg, .marker, .ask').length * ROW
}
const saved: Record<string, PropertyDescriptor | undefined> = {}
beforeAll(() => {
  for (const key of ['scrollHeight', 'clientHeight', 'scrollTop']) {
    saved[key] = Object.getOwnPropertyDescriptor(Element.prototype, key)
  }
  Object.defineProperty(Element.prototype, 'scrollHeight', {
    configurable: true,
    get(this: Element) {
      return isScroller(this) ? heightOf(this) : 0
    },
  })
  Object.defineProperty(Element.prototype, 'clientHeight', {
    configurable: true,
    get(this: Element) {
      return isScroller(this) ? VIEW : 0
    },
  })
  Object.defineProperty(Element.prototype, 'scrollTop', {
    configurable: true,
    get(this: Element) {
      return tops.get(this) ?? 0
    },
    set(this: Element, value: number) {
      tops.set(this, Math.max(0, Math.min(value, heightOf(this) - VIEW)))
    },
  })
})
afterAll(() => {
  for (const [key, d] of Object.entries(saved)) if (d) Object.defineProperty(Element.prototype, key, d)
})

afterEach(() => {
  // @ts-expect-error clear a stub between tests
  delete window.matchMedia
})

const scroller = () => document.querySelector('.transcript') as HTMLElement

function scrollTo(top: number) {
  const el = scroller()
  el.scrollTop = top
  fireEvent.scroll(el)
}

const rows = (n: number, turn: string, prefix = turn) => Array.from({ length: n }, (_, i) => message(`${prefix}-${i}`, turn))

describe('SessionView', () => {
  it('shows the native ID fetched from detail separately from the Hennery ID', async () => {
    const native = 'native-session-42'
    const s = server({ pages: [() => json(page([]))], detail: () => json(detail('claude', { agent_session_id: native })) })
    const summary: SessionSummary = { ...detail('claude'), question_waits: false, operator_attention: 0, parent_handled_questions: 0 }
    render(<SessionView id={ID} summary={summary} timing={FAST} />, { wrapper: s.wrapper })
    fireEvent.click(await screen.findByRole('button', { name: 'Session details' }))
    expect(await screen.findByText(native, { exact: true })).toBeVisible()
    expect(screen.getByText('Hennery session ID', { exact: true }).nextElementSibling).toHaveTextContent(ID)
    expect(screen.getByText('Claude session ID', { exact: true }).nextElementSibling).toHaveTextContent(native)
  })

  it('does not show Codex pending when the same hat has a newer Claude override', async () => {
    const source: McpSourceSnapshot = { policy: 'legacy', revision: 1, request_id: 'codex-attach' }
    const s = server({ pages: [() => json(page([]))], hats: () => json([
      { id: 'hat1', name: 'Work', colour: '#123456', mcp_source_policy: 'legacy', mcp_policy_revision: 0,
        mcp_source_overrides: { claude: { policy: 'managed_only', revision: 9 }, codex: { policy: 'legacy', revision: 1 } } },
    ]), detail: () => json(detail('codex', { mcp_source_policy: { policy: 'legacy', revision: 1, requested: source, applied: source } })) })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await showDetailsTab('Details')
    const policy = await screen.findByRole('region', { name: 'MCP sources' })
    expect(policy).toHaveTextContent('Hat setting: Existing / adapter defaults')
    expect(policy).toHaveTextContent('Last confirmed attach: Existing / adapter defaults')
    expect(policy).not.toHaveTextContent('next start or resume')
    expect(policy).not.toHaveTextContent('Only MCP configured in Hennery')
  })

  it.each([1, 9])('shows the new hat policy after reassignment to revision %s', async revision => {
    const source: McpSourceSnapshot = { policy: 'managed_plus_native', revision: 9, request_id: 'old-hat' }
    const s = server({
      pages: [() => json(page([]))],
      hats: () => json([
        { id: 'hat1', name: 'Old hat', colour: '#123456', mcp_source_policy: 'managed_plus_native', mcp_policy_revision: 9 },
        { id: 'hat2', name: 'New hat', colour: '#654321', mcp_source_policy: 'managed_only', mcp_policy_revision: revision },
      ]),
      detail: () => json(detail('claude', { lifecycle: 'parked', mcp_source_policy: {
        policy: 'managed_plus_native', revision: 9, requested: source, applied: source,
      } })),
    })
    const summary = { ...detail('claude', { lifecycle: 'parked' }), pending: undefined } as unknown as SessionSummary
    const view = render(<SessionView id={ID} summary={summary} timing={FAST} />, { wrapper: s.wrapper })
    await showDetailsTab('Details')
    await waitFor(() => expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Hat setting: Hennery and runtime-native MCP'))
    view.rerender(<SessionView id={ID} summary={{ ...summary, hat_id: 'hat2' }} timing={FAST} />)
    await waitFor(() => expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Hat setting: Only MCP configured in Hennery'))
    expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Last confirmed attach: Hennery and runtime-native MCP')
    expect(screen.getByRole('region', { name: 'MCP sources' })).toHaveTextContent('next start or resume')
    await waitFor(() => expect(s.of(DETAIL)).toHaveLength(2))
  })

  it('keeps a newer same-hat setting when a refreshed GET reports an older revision', async () => {
    const source: McpSourceSnapshot = { policy: 'managed_only', revision: 1, request_id: 'confirmed' }
    let stale = false
    const s = server({
      pages: [() => json(page([]))],
      hats: () => json([{ id: 'hat1', name: 'Work', colour: '#123456',
        mcp_source_policy: 'managed_plus_native', mcp_policy_revision: 9 }]),
      detail: () => json(detail('claude', { mcp_source_policy: {
        policy: stale ? 'managed_only' : 'managed_plus_native', revision: stale ? 1 : 9,
        requested: source, applied: source,
      } })),
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await showDetailsTab('Details')
    await waitFor(() => expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Hat setting: Hennery and runtime-native MCP'))
    stale = true
    await act(async () => s.streams[0].event('catalog_changed', { session_id: ID, config_options: [], commands: [] }))
    await waitFor(() => expect(s.of(DETAIL)).toHaveLength(2))
    expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Hat setting: Hennery and runtime-native MCP')
    expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Last confirmed attach: Only MCP configured in Hennery')
    expect(screen.getByRole('region', { name: 'MCP sources' })).toHaveTextContent('next start or resume')
  })

  it('lets the operator mark a completed child result read without sending a prompt or acknowledging attention', async () => {
    const s = server({ pages: [() => json(page([message('child-result', 'child-turn', 'Child work completed')]))] })
    const summary: SessionSummary = { ...detail('codex'), question_waits: false, operator_attention: 0, parent_handled_questions: 0,
      review: { event_id: 10, turn_id: 'child-turn', outcome: 'completed' },
      family: { revision: 1, parent: { session_id: 'parent1', title: 'Parent', agent: 'claude' }, children: [],
        child_counts: { total: 0, active: 0, waiting: 0 }, attention: 0 } }
    render(<SessionView id={ID} summary={summary} timing={FAST} />, { wrapper: s.wrapper })
    const action = await screen.findByRole('button', { name: 'Mark as read' })
    fireEvent.click(action)
    await screen.findByRole('button', { name: 'Read' })
    const posts = s.calls.filter(call => call.method === 'POST')
    expect(posts.map(call => call.path)).toEqual([PAGE + '/read'])
    const request = s.fetch.mock.calls.find(([, options]) => options?.method === 'POST')
    expect(JSON.parse(String(request?.[1]?.body))).toEqual({ event_id: 10 })
  })

  it('opens at the end of the transcript', async () => {
    const s = server({ pages: [() => json(page(rows(10, 't5')))] })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-9')
    expect(scroller().scrollTop).toBe(10 * ROW - VIEW)
  })

  it('loads earlier turns from a button, keeping the reader’s place', async () => {
    const s = server({
      pages: [() => json(page(rows(10, 't5'), true))],
      older: { t5: () => json(page(rows(4, 't4'), false)) },
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-9')
    scrollTo(300)
    fireEvent.click(screen.getByRole('button', { name: /Load older entries/ }))
    await screen.findByText('t4-0')
    expect(s.of(PAGE).map((c) => new URL(c.path, 'http://h').searchParams.get('before_turn'))).toEqual([null, 't5'])
    // The rows on screen stay where they were: four rows went in above them.
    expect(scroller().scrollTop).toBe(300 + 4 * ROW)
    // Nothing older is left: no button.
    expect(screen.queryByRole('button', { name: /Load older entries/ })).toBeNull()
  })

  it('loads earlier turns on scrolling to the top', async () => {
    const s = server({
      pages: [() => json(page(rows(10, 't5'), true))],
      older: { t5: () => json(page(rows(4, 't4'), false)) },
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-9')
    scrollTo(0)
    await screen.findByText('t4-0')
    expect(scroller().scrollTop).toBe(4 * ROW)
  })

  it('does not load earlier turns while scrolling below the top', async () => {
    const s = server({ pages: [() => json(page(rows(10, 't5'), true))] })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-9')
    scrollTo(400)
    expect(s.of(PAGE)).toHaveLength(1)
  })

  it('follows new items while the reader is at the end', async () => {
    const s = server({ pages: [() => json(page(rows(5, 't5')))] })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-4')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    act(() => s.streams[0].event('item', message('t5-new', 't5')))
    await screen.findByText('t5-new')
    expect(scroller().scrollTop).toBe(6 * ROW - VIEW)
  })

  it('leaves the reader where they are when scrolled up', async () => {
    const s = server({ pages: [() => json(page(rows(8, 't5')))] })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-7')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    scrollTo(200)
    act(() => s.streams[0].event('item', message('t5-new', 't5')))
    await screen.findByText('t5-new')
    expect(scroller().scrollTop).toBe(200)
  })

  it('says “Reconnecting…” while it resyncs, then “Resynced” for a moment', async () => {
    let release!: (r: Response) => void
    const s = server({
      pages: [() => json(page(rows(2, 't5'))), () => new Promise<Response>((r) => (release = r))],
    })
    // "Resynced" shows long enough to be seen on a loaded machine.
    render(<SessionView id={ID} timing={{ ...FAST, resyncedMs: 1500 }} />, { wrapper: s.wrapper })
    await screen.findByText('t5-1')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    expect(screen.queryByText('Reconnecting…')).toBeNull()
    act(() => s.streams[0].event('resync_required', {}))
    expect(await screen.findByText('Reconnecting…')).toBeInTheDocument()
    await act(async () => release(json(page(rows(3, 't6')))))
    expect(await screen.findByText('Resynced')).toBeInTheDocument()
    expect(screen.queryByText('Reconnecting…')).toBeNull()
    expect(screen.getByText('t6-2')).toBeInTheDocument()
    await waitFor(() => expect(s.of(DETAIL)).toHaveLength(2))
    await waitFor(() => expect(screen.queryByText('Resynced')).toBeNull(), { timeout: 5000 })
  })

  it('an id no session has (404) is no session at this address, and opens no stream', async () => {
    const s = server({ pages: [() => json({ code: 'not_found', message: 'gone' }, 404)], detail: () => json({ code: 'not_found', message: 'no' }, 404) })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    expect(await screen.findByRole('heading', { name: 'No session at this address' })).toBeInTheDocument()
    expect(screen.getByText(ID)).toBeInTheDocument()
    expect(s.of(STREAM)).toHaveLength(0)
  })

  it('a tombstone (410) was deleted: what is left comes from the server, and the draft is kept', async () => {
    sessionStorage.setItem(`hennery.draft.${ID}`, 'not yet sent')
    const s = server({
      pages: [() => json({ code: 'not_found', message: 'gone' }, 404)],
      detail: () => json({ code: 'deleted', message: 'gone' }, 410),
      leftovers: () => json({ host_transcript: [], workspace: { id: 'w1', host_id: 'h1', root: '/srv/wt', branch: 'kept-branch', state: 'ready' } }),
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    expect(await screen.findByRole('heading', { name: `${ID} was deleted` })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: 'What is left' })).toBeInTheDocument()
    const items = screen.getAllByRole('listitem').map(li => [li.querySelector('strong'), li.querySelector('div > span')].map(el => el?.textContent?.replace(/\s+/g, ' ').trim()).join(' '))
    expect(items).toEqual([
      'The branch kept-branch is kept Its worktree is removed when nobody uses it. See worktrees',
      'You had not sent a message not yet sent',
    ])
    expect(screen.getByRole('button', { name: 'Copy' })).toBeInTheDocument()
    expect(sessionStorage.getItem(`hennery.draft.${ID}`)).toBe('not yet sent')
    expect(s.of(STREAM)).toHaveLength(0)
  })

  it('clears the transcript and related family links when the stream removes the session', async () => {
    const s = server({ pages: [() => json(page(rows(2, 't5')))] })
    const summary: SessionSummary = { ...detail('codex'), question_waits: false, operator_attention: 0, parent_handled_questions: 0,
      family: { revision: 1, parent: { session_id: 'parent1', title: 'Related parent', agent: 'claude' }, children: [],
        child_counts: { total: 0, active: 0, waiting: 0 }, attention: 0 } }
    render(<SessionView id={ID} summary={summary} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-1')
    expect(await screen.findByRole('link', { name: 'Related parent', hidden: true })).toHaveAttribute('href', '/sessions/parent1')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    act(() => s.streams[0].event('session_removed', { session_id: ID }))
    expect(await screen.findByRole('heading', { name: 'No session at this address' })).toBeInTheDocument()
    expect(screen.queryByText('t5-1')).toBeNull()
    expect(screen.queryByRole('region', { name: 'Session family' })).toBeNull()
    expect(screen.queryByRole('link', { name: 'Related parent', hidden: true })).toBeNull()
  })

  it.each([
    ['claude', 'Claude'],
    ['codex', 'Codex'],
    ['my-agent', 'my-agent'],
  ])('labels the %s agent “%s”, and the user “You”', async (agent, label) => {
    const user = { id: 'u', version: 1, first_event_id: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: 't5', kind: 'user_turn', content: [{ type: 'text', text: 'hello' }] } as Item
    const s = server({ pages: [() => json(page([user, message('m', 't5')]))], detail: () => json(detail(agent)) })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await waitFor(() => expect(Array.from(container.querySelectorAll('.msg-who')).map((e) => e.textContent)).toEqual(['You', label]))
    // The avatars carry a letter of the label, never anyone's initials.
    expect(Array.from(container.querySelectorAll('.avatar')).map((e) => e.textContent)).toEqual(['Y', label[0].toUpperCase()])
  })

  it('lists the hook sets applied to the session in its details', async () => {
    const s = server({
      pages: [() => json(page(rows(1, 't5')))],
      detail: () => json(detail('claude', { hook_sets: [{ id: 'h1', name: 'guard', content_hash: 'abc' }] })),
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await showDetailsTab('Details')
    const term = await screen.findByText('Hook sets')
    expect(term.tagName).toBe('DT')
    expect(term.nextElementSibling).toHaveTextContent('guard')
  })

  it('refreshes delivery after this tab successfully resumes', async () => {
    let count = 1
    const s = server({
      pages: [() => json(page(rows(1, 't5')))],
      detail: () => json(detail('codex', { lifecycle: 'parked', mcp_delivery: {
        mode: 'unisolated', servers: count, at: '2026-10-13T00:00:00Z',
      } })),
      resume: () => { count = 2; return json({ session_id: ID, lifecycle: 'active' }, 202) },
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await showDetailsTab('Details')
    await waitFor(() => expect(screen.getByRole('region', { name: 'MCP delivery' })).toHaveTextContent('1 MCP servers.'))
    fireEvent.click(screen.getByRole('button', { name: 'Resume' }))
    await waitFor(() => expect(screen.getByRole('region', { name: 'MCP delivery' })).toHaveTextContent('2 MCP servers.'))
    expect(s.of(DETAIL)).toHaveLength(2)
  })
  it('refreshes confirmed MCP policy after a rapid resume without a rendered lifecycle change', async () => {
    let source: McpSourceSnapshot = { policy: 'managed_only', revision: 1, request_id: 'old' }
    const s = server({
      pages: [() => json(page([]))],
      hats: () => json([{ id: 'hat1', name: 'Work', colour: '#123456',
        mcp_source_policy: 'legacy', mcp_policy_revision: 0 }]),
      detail: () => json(detail('claude', { mcp_source_policy: {
        policy: 'managed_plus_native', revision: 2, requested: source, applied: source,
      } })),
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await showDetailsTab('Details')
    await waitFor(() => expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Last confirmed attach: Only MCP configured in Hennery'))
    expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Hat setting: Hennery and runtime-native MCP')
    source = { policy: 'managed_plus_native', revision: 2, request_id: 'resumed' }
    act(() => s.streams[0].event('catalog_changed', { session_id: ID, config_options: [], commands: [] }))
    await waitFor(() => expect(screen.getByRole('region', { name: 'MCP sources' }))
      .toHaveTextContent('Last confirmed attach: Hennery and runtime-native MCP'))
    expect(s.of(DETAIL)).toHaveLength(2)
  })

  it('shows a delivery-read error as escaped and visibly isolated text', async () => {
    const s = server({ pages: [() => json(page([]))], detail: () => json({ code: 'failed', message: '<i>cannot\u202Eread' }, 500) })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    const error = await screen.findByText('<i>cannot<U+202E>read')
    expect(error.tagName).toBe('BDI'); expect(error.querySelector('i')).toBeNull()
  })

  it('reads the header from the session’s detail when no summary is given', async () => {
    const s = server({
      pages: [() => json(page(rows(1, 't5')))],
      detail: () => json(detail('codex', { title: 'Fix the build', git_branch: 'main', model: 'gpt-x', mode: 'auto', activity: 'running' })),
    })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    const head = (await screen.findByRole('heading', { name: 'Fix the build' })).closest('header') as HTMLElement
    const h = within(head)
    await waitFor(() => expect(h.getByLabelText('Host')).toHaveTextContent('build-box'))
    expect(h.getByLabelText('Agent')).toHaveTextContent('Codex')
    expect(h.getByLabelText('Branch')).toHaveTextContent('main')
    expect(h.getByLabelText('Model')).toHaveTextContent('gpt-x')
    expect(h.getByLabelText('Mode')).toHaveTextContent('auto')
    expect(h.getByText('Running')).toBeInTheDocument()
    expect(s.of(DETAIL)).toHaveLength(1)
  })

  it('says “Waiting on a question” from the detail for a question outside a turn', async () => {
    // The detail has no `question_waits` (the real type has none), and a
    // question outside a turn leaves `activity` idle: its pending request
    // says it.
    const pending = {
      pending_id: 'p1',
      session_id: ID,
      kind: 'permission',
      state: 'open',
      payload: {},
      answered: false,
    } as SessionDetail['pending'][number]
    const s = server({ pages: [() => json(page(rows(1, 't5')))], detail: () => json(detail('claude', { activity: 'idle', pending: [pending] })) })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await waitFor(() => expect(container.querySelector('header .badge')?.textContent).toBe('Waiting on a question'))
    expect(container.querySelector('header .badge')?.className).toBe('badge ui-status ui-status-wait')
    expect(s.of(DETAIL)).toHaveLength(1)
  })

  it('reads an idle detail with no pending request as “Idle”', async () => {
    const s = server({ pages: [() => json(page(rows(1, 't5')))], detail: () => json(detail('claude', { activity: 'idle' })) })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await waitFor(() => expect(container.querySelector('header .badge')?.textContent).toBe('Idle'))
  })

  it('keeps the summary-fed header while reading detail for MCP delivery', async () => {
    const summary = { ...detail('claude'), pending: undefined, title: undefined, question_waits: true } as unknown as SessionSummary
    const s = server({ pages: [() => json(page(rows(1, 't5')))] })
    render(<SessionView id={ID} summary={summary} timing={FAST} />, { wrapper: s.wrapper })
    // No title: the project directory's name.
    expect(await screen.findByRole('heading', { name: 'project' })).toBeInTheDocument()
    expect(screen.getByText('Waiting on a question')).toBeInTheDocument()
    await screen.findByText('t5-0')
    expect(s.of(DETAIL)).toHaveLength(1)
    await showDetailsTab('Details')
    expect(screen.getByRole('region', { name: 'MCP delivery' })).toHaveTextContent('MCP delivery is unknown.')
  })

  it('follows the summary it is given as it changes', async () => {
    const base = { ...detail('claude'), pending: undefined, title: 'A task' } as unknown as SessionSummary
    const s = server({ pages: [() => json(page(rows(1, 't5')))] })
    const { rerender } = render(<SessionView id={ID} summary={base} timing={FAST} />, { wrapper: s.wrapper })
    const head = (await screen.findByRole('heading', { name: 'A task' })).closest('header') as HTMLElement
    expect(within(head).getByText('Idle')).toBeInTheDocument()
    rerender(<SessionView id={ID} summary={{ ...base, activity: 'running', title: 'A renamed task' }} timing={FAST} />)
    expect(within(head).getByText('Running')).toBeInTheDocument()
    expect(within(head).getByRole('heading', { name: 'A renamed task' })).toBeInTheDocument()
    expect(s.of(DETAIL)).toHaveLength(1)
  })

  it('takes the summary over a detail fetched before it came', async () => {
    const s = server({ pages: [() => json(page(rows(1, 't5')))], detail: () => json(detail('codex', { title: 'From the detail' })) })
    const { rerender } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByRole('heading', { name: 'From the detail' })
    const summary = { ...detail('codex'), pending: undefined, title: 'From the list' } as unknown as SessionSummary
    rerender(<SessionView id={ID} summary={summary} timing={FAST} />)
    expect(await screen.findByRole('heading', { name: 'From the list' })).toBeInTheDocument()
  })

  it('keeps the newest cached summary when a search drops it, without another detail read', async () => {
    const s = server({ pages: [() => json(page(rows(1, 't5')))], detail: () => json(detail('codex', { title: 'From the detail' })) })
    const { rerender } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByRole('heading', { name: 'From the detail' })
    const summary = { ...detail('codex'), pending: undefined, title: 'From the list' } as unknown as SessionSummary
    rerender(<SessionView id={ID} summary={summary} timing={FAST} />)
    await screen.findByRole('heading', { name: 'From the list' })
    rerender(<SessionView id={ID} timing={FAST} />)
    expect(screen.getByRole('heading', { name: 'From the list' })).toBeInTheDocument()
    expect(s.of(DETAIL)).toHaveLength(1)
  })

  it.each([
    [{ lifecycle: 'starting' }, 'Starting', 'wait'],
    [{ activity: 'blocked' }, 'Waiting on a question', 'wait'],
    [{ lifecycle: 'parked' }, 'Parked', 'park'],
    [{ lifecycle: 'parked', presumed_parked: true }, 'Host offline', 'park'],
    [{ lifecycle: 'closed' }, 'Closed', 'idle'],
    [{ lifecycle: 'failed', failure_reason: 'agent_not_logged_in' }, 'Failed', 'fail'],
    // Waiting on a question wins over every lifecycle, as on the row.
    [{ lifecycle: 'parked', question_waits: true }, 'Waiting on a question', 'wait'],
    [{ lifecycle: 'closed', activity: 'blocked' }, 'Waiting on a question', 'wait'],
    [{ lifecycle: 'starting', question_waits: true }, 'Waiting on a question', 'wait'],
  ] as [Partial<SessionDetail> & { question_waits?: boolean }, string, string][])('reads %o as “%s”, as the row does', async (patch, text, tone) => {
    const summary = { ...detail('claude', patch), pending: undefined } as unknown as SessionSummary
    const s = server({ pages: [() => json(page(rows(1, 't5')))] })
    const { container } = render(<SessionView id={ID} summary={summary} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-0')
    expect(container.querySelector('header .badge')?.textContent).toBe(text)
    expect(container.querySelector('header .badge')?.className).toBe(`badge ui-status ui-status-${tone}`)
    // The reason in words, never its code.
    if (patch.failure_reason) {
      expect(container.querySelector('header')?.textContent).toContain('Reason: the agent is not logged in on the host')
      expect(container.querySelector('header')?.textContent).not.toContain(patch.failure_reason)
    }
  })

  it('shows the newest plan’s steps in the Plan panel', async () => {
    const plan = (id: string, step: string) =>
      ({ id, version: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: 't5', kind: 'plan', entries: [{ content: step, status: 'in_progress' }] }) as Item
    const s = server({ pages: [() => json(page([plan('p1', 'old step'), plan('p2', 'new step')]))] })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findAllByText('new step')
    await showDetailsTab('Plan')
    const header = container.querySelector('.session-details .steps') as HTMLElement
    expect(within(header).getAllByText('new step').length).toBeGreaterThan(0)
    expect(within(header).queryByText('old step')).toBeNull()
  })

  it('keeps the root’s plan in the Plan panel when a subagent’s plan is newer', async () => {
    const plan = (id: string, step: string, subagent?: string) =>
      ({ id, version: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: 't5', kind: 'plan', entries: [{ content: step, status: 'in_progress' }], subagent }) as Item
    const s = server({ pages: [() => json(page([plan('p1', 'root step'), plan('p2', 'scout step', 'sub')]))] })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findAllByText('scout step')
    await showDetailsTab('Plan')
    const header = container.querySelector('.session-details .steps') as HTMLElement
    expect(within(header).getAllByText('root step').length).toBeGreaterThan(0)
    expect(within(header).queryByText('scout step')).toBeNull()
  })

  it.each([
    ['a reset with one plan', false, true, 'No plan has been shared.'],
    ['one of two root plans', true, true, 'keep step'],
    ['a child removal with the same wire ID', false, false, 'old step'],
  ])('clears only the matching plan in the Plan panel for %s', async (_label, other, clearRoot, expected) => {
    const plan = (id: string, key: string, version: number, entries: { content: string }[]) =>
      ({ id, version, first_event_id: version, ts: '2026-10-02T10:00:00.000Z', turn_id: version <= 2 ? 't1' : 't5', kind: 'plan', plan_key: key, entries }) as Item
    const old = plan('t1:plan:a', 'root:a', 2, [{ content: 'old step' }])
    const keep = plan('t1:plan:b', 'root:b', 1, [{ content: 'keep step' }])
    const removed = plan('t5:plan:a', 'root:a', 3, [])
    const unknown = plan('t5:plan:c', 'child:a', 4, [])
    const s = server({ pages: [() => json(page([...(other ? [keep] : []), old, ...(clearRoot ? [removed] : []), unknown]))] })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('old step')
    await showDetailsTab('Plan')
    const panel = container.querySelector('.session-details')!
    if (clearRoot) expect(panel).not.toHaveTextContent('old step')
    expect(panel).toHaveTextContent(expected)
  })

  it('names the hats of a reassignment from the hat list', async () => {
    const moved = { id: 'mv', version: 1, first_event_id: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: 't5', kind: 'marker', marker: 'hat_reassigned', from: 'h-a', to: 'h-b' } as Item
    const s = server({
      pages: [() => json(page([moved]))],
      hats: () => json([{ id: 'h-a', name: 'Work' }, { id: 'h-b', name: 'Home' }]),
    })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await waitFor(() => expect(container.querySelector('.marker')?.textContent).toContain('from Work to Home'))
  })

  it('reads hats once for the actual session accent even without a reassignment', async () => {
    const s = server({ pages: [() => json(page(rows(1, 't5')))] })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-0')
    expect(s.of('/api/hats')).toHaveLength(1)
  })

  it('has a way back to the list', async () => {
    const s = server({ pages: [() => json(page(rows(1, 't5')))] })
    render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    expect(await screen.findByRole('link', { name: 'Back to sessions' })).toHaveAttribute('href', '/sessions')
  })

  it('keeps the phone details closed and the transcript plan reachable', async () => {
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query === '(max-width: 767px)',
      addEventListener: () => {},
      removeEventListener: () => {},
    })) as unknown as typeof window.matchMedia
    const plan = { id: 'p', version: 1, first_event_id: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: 't5', kind: 'plan', entries: [{ content: 'a', status: 'in_progress' }] } as Item
    const s = server({ pages: [() => json(page([plan]))] })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findAllByText('a')
    expect(screen.getByRole('button', { name: 'Session details' })).toHaveAttribute('aria-pressed', 'false')
    expect(screen.queryByRole('tab', { name: 'Plan' })).not.toBeInTheDocument()
    expect((container.querySelector('.transcript .steps') as HTMLDetailsElement).open).toBe(true)
  })
})

/** The transcript's rows, by the text of each message (its id). */
const shown = () => Array.from(document.querySelectorAll('.transcript .bubble')).map((b) => b.textContent)

describe('the tail window', () => {
  it(`renders at most the newest ${TAIL} items on open`, async () => {
    // The windowing measurement's threshold under load.
    expect(TAIL).toBe(200)
    // Markers: a cheap row, so the real window size stays quick under load.
    const markers = Array.from(
      { length: TAIL + 30 },
      (_, i) => ({ id: `m${i}`, version: 1, first_event_id: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: 't5', kind: 'marker', marker: 'host_back' }) as Item,
    )
    const s = server({ pages: [() => json(page(markers))] })
    const { container } = render(<SessionView id={ID} timing={FAST} />, { wrapper: s.wrapper })
    await waitFor(() => expect(container.querySelectorAll('.marker')).toHaveLength(TAIL))
    // Nothing older on the server, but rows are held: the way up stays.
    expect(screen.getByRole('button', { name: /Load older entries/ })).toBeInTheDocument()
    expect(scroller().scrollTop).toBe(TAIL * ROW - VIEW)
  })

  it('reveals held rows before fetching, and fetches only once none is held', async () => {
    const s = server({
      pages: [() => json(page(rows(11, 't5'), true))],
      older: { t5: () => json(page(rows(6, 't4'), false)) },
    })
    render(<SessionView id={ID} tail={4} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-10')
    expect(shown()).toEqual(['t5-7', 't5-8', 't5-9', 't5-10'])
    const earlier = () => fireEvent.click(screen.getByRole('button', { name: /Load older entries/ }))
    earlier()
    await screen.findByText('t5-3')
    expect(shown()).toHaveLength(8)
    earlier()
    await screen.findByText('t5-0')
    expect(shown()).toHaveLength(11)
    // Two reveals, no fetch.
    expect(s.of(PAGE)).toHaveLength(1)
    earlier()
    // Nothing held: now the turns before, and up to a window of them shown.
    await screen.findByText('t4-2')
    expect(s.of(PAGE).map((c) => new URL(c.path, 'http://h').searchParams.get('before_turn'))).toEqual([null, 't5'])
    expect(shown().slice(0, 5)).toEqual(['t4-2', 't4-3', 't4-4', 't4-5', 't5-0'])
    expect(screen.queryByText('t4-1')).toBeNull()
  })

  it('keeps the reader’s place when held rows are revealed, from the button or the top', async () => {
    const s = server({ pages: [() => json(page(rows(15, 't5')))] })
    render(<SessionView id={ID} tail={6} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-14')
    // Below the top (a view's height from it): scrolling there reveals
    // nothing by itself.
    scrollTo(300)
    expect(shown()).toHaveLength(6)
    fireEvent.click(screen.getByRole('button', { name: /Load older entries/ }))
    await screen.findByText('t5-3')
    expect(scroller().scrollTop).toBe(300 + 6 * ROW)
    scrollTo(0)
    await screen.findByText('t5-0')
    expect(scroller().scrollTop).toBe(3 * ROW)
    expect(s.of(PAGE)).toHaveLength(1)
  })

  it('goes back to the tail when the reader comes back to the end with more than twice the window shown', async () => {
    const s = server({ pages: [() => json(page(rows(15, 't5')))] })
    render(<SessionView id={ID} tail={4} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-14')
    const earlier = () => fireEvent.click(screen.getByRole('button', { name: /Load older entries/ }))
    earlier()
    await screen.findByText('t5-7')
    expect(shown()).toHaveLength(8)
    // Away from the end and back: twice the window is not too much.
    scrollTo(300)
    scrollTo(8 * ROW - VIEW)
    expect(shown()).toHaveLength(8)
    earlier()
    await screen.findByText('t5-3')
    expect(shown()).toHaveLength(12)
    // Back at the end with three windows shown: the tail again, at the end.
    scrollTo(300)
    scrollTo(12 * ROW - VIEW)
    await waitFor(() => expect(shown()).toEqual(['t5-11', 't5-12', 't5-13', 't5-14']))
    expect(scroller().scrollTop).toBe(4 * ROW - VIEW)
    // The rows are still held: the way up is a reveal, not a fetch.
    earlier()
    await screen.findByText('t5-7')
    expect(s.of(PAGE)).toHaveLength(1)
  })

  it('pins its first row by id: a new item at the end leaves it, and shows while at the end', async () => {
    const s = server({ pages: [() => json(page(rows(6, 't5')))] })
    render(<SessionView id={ID} tail={4} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-5')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    expect(shown()).toEqual(['t5-2', 't5-3', 't5-4', 't5-5'])
    act(() => s.streams[0].event('item', message('t5-new', 't5')))
    await screen.findByText('t5-new')
    expect(shown()).toEqual(['t5-2', 't5-3', 't5-4', 't5-5', 't5-new'])
    expect(scroller().scrollTop).toBe(5 * ROW - VIEW)
  })

  it('shows nothing new for an upsert of a held row, or a new row of a held turn', async () => {
    const s = server({ pages: [() => json(page([...rows(3, 't4'), ...rows(4, 't5')]))] })
    render(<SessionView id={ID} tail={4} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-3')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    act(() => s.streams[0].event('item', { ...message('t4-0', 't4', 'changed'), version: 2 }))
    act(() => s.streams[0].event('item', message('t4-new', 't4')))
    act(() => s.streams[0].event('item', message('t5-new', 't5')))
    await screen.findByText('t5-new')
    expect(shown()).toEqual(['t5-0', 't5-1', 't5-2', 't5-3', 't5-new'])
    expect(screen.queryByText('changed')).toBeNull()
    expect(screen.queryByText('t4-new')).toBeNull()
  })

  it('goes back to the tail, and to the end, on a resync', async () => {
    // The same ids come back: the resync itself, not a missing row, resets.
    const s = server({ pages: [() => json(page(rows(10, 't5'))), () => json(page(rows(10, 't5'), false, 20))] })
    render(<SessionView id={ID} tail={5} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-9')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    fireEvent.click(screen.getByRole('button', { name: /Load older entries/ }))
    await screen.findByText('t5-0')
    scrollTo(150)
    act(() => s.streams[0].event('resync_required', {}))
    await waitFor(() => expect(s.streams).toHaveLength(2))
    await waitFor(() => expect(shown()).toEqual(['t5-5', 't5-6', 't5-7', 't5-8', 't5-9']))
    expect(scroller().scrollTop).toBe(5 * ROW - VIEW)
  })

  it('goes to the end on a resync even when the new rows hold the old first one', async () => {
    const again = [...rows(2, 't4'), message('t5-5', 't5'), message('t5-6', 't5')]
    const s = server({ pages: [() => json(page(rows(10, 't5'))), () => json(page(again, false, 20))] })
    render(<SessionView id={ID} tail={5} timing={FAST} />, { wrapper: s.wrapper })
    await screen.findByText('t5-9')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    scrollTo(150)
    act(() => s.streams[0].event('resync_required', {}))
    await waitFor(() => expect(shown()).toEqual(['t4-0', 't4-1', 't5-5', 't5-6']))
    // Not rows prepended above the reader: the end.
    expect(scroller().scrollTop).toBe(4 * ROW - VIEW)
  })
})

async function showDetailsTab(name: 'Family' | 'Plan' | 'Details') {
  fireEvent.click(screen.getByRole('button', { name: 'Session details' }))
  const tab = screen.queryByRole('tab', { name })
  if (tab) fireEvent.click(tab)
  else await screen.findByRole('region', { name })
}

// Pages by entries (redesign 2026-12 §5.1): the view over them.
describe('conversation history by entries', () => {
  const at = (id: string, entry: number, turn = 't9'): Item => ({ ...message(id, turn, id), ts: `2026-10-02T10:${String(Math.floor(entry / 60)).padStart(2, '0')}:${String(entry % 60).padStart(2, '0')}.000Z`, entry })
  const range = (from: number, to: number, turn = 't9') => Array.from({ length: to - from + 1 }, (_, i) => at(`e${from + i}`, from + i, turn))
  function entryPage(items: Item[], over: Partial<EntryPage> = {}): EntryPage {
    const older = over.older ?? items[0]?.entry !== 1
    const first = items[0]?.entry ?? 1
    return { items, pinned: [], revision: 10, epoch: 'e1', older, before: older ? `c${first}` : undefined, entries: 300, generation: 1, turn: { group_id: 't9', entry: 1, text: 'Address the review comments', started_at: '2026-10-02T10:00:00.000Z', entries_before: first - 1, entries: 300 }, ...over }
  }
  /** A server by entries over `all`: the newest `entries` first, older by
   *  the cursor `c<entry>`; `fail` answers a cursor with a status; `page`
   *  dresses each page (a limit, pinned questions). */
  function entriesServer(all: Item[], options: { fail?: Record<string, number>; page?: (page: EntryPage) => EntryPage; hats?: () => Answer; detail?: () => Answer } = {}) {
    const dress = options.page ?? (page => page)
    return server({
      pages: [() => json(page([message('legacy', 't9')], true))],
      hats: options.hats,
      detail: options.detail,
      entries: (url) => {
        const before = url.searchParams.get('before')
        const n = Number(url.searchParams.get('entries'))
        if (before === null) return json(dress(entryPage(all.slice(-n))))
        const fail = options.fail?.[before]
        if (fail !== undefined) return json({ code: 'x', message: 'x' }, fail)
        const to = Number(before.slice(1))
        return json(dress(entryPage(all.filter(item => item.entry! < to).slice(-n))))
      },
    })
  }
  const older = () => screen.getByRole('button', { name: /Load older entries|Loading…/ })

  it('opens at the end of the newest 100 entries, and loads the 100 before on scrolling up, keeping the reader’s place', async () => {
    const s = entriesServer(range(1, 250))
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    expect(shown()).toHaveLength(100)
    expect(scroller().scrollTop).toBe(100 * ROW - VIEW)
    expect(s.entriesOf().map(u => u.search)).toEqual(['?entries=100'])
    // Within a view's height of the top: the page before, by cursor.
    scrollTo(250)
    await screen.findByText('e51')
    expect(s.entriesOf().map(u => u.search)).toEqual(['?entries=100', '?entries=100&before=c151'])
    // A hundred rows went in above: the rows on screen stay where they were.
    expect(scroller().scrollTop).toBe(250 + 100 * ROW)
    expect(shown()).toHaveLength(200)
    // Still a way up: the button, a real one.
    expect(older()).toHaveTextContent('Load older entries')
    fireEvent.click(older())
    await screen.findByText('e1')
    expect(screen.queryByRole('button', { name: /Load older entries/ })).toBeNull()
    expect(screen.getByText(/^Session started, /)).toBeInTheDocument()
  })

  it('a page that fails says so, with “Try again”, and scrolling up asks nothing more', async () => {
    const s = entriesServer(range(1, 250), { fail: { c151: 500 } })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    scrollTo(0)
    const alert = await screen.findByRole('alert')
    expect(alert).toHaveTextContent('Could not load older entries.')
    scrollTo(10); scrollTo(0)
    expect(s.entriesOf()).toHaveLength(2)
    expect(screen.queryByRole('button', { name: /Load older entries/ })).toBeNull()
    // The rows on screen are untouched.
    expect(shown()).toHaveLength(100)
    fireEvent.click(within(alert).getByRole('button', { name: 'Try again' }))
    expect(s.entriesOf()).toHaveLength(3)
  })

  it('new entries while the reader is scrolled up leave the view and show “Latest”, which goes to the end', async () => {
    const s = entriesServer(range(1, 250))
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    scrollTo(5000)
    expect(screen.queryByRole('button', { name: /Latest/ })).toBeNull()
    act(() => { s.streams[0].event('item', { ...at('e251', 251), version: 11 }); s.streams[0].event('item', { ...at('e252', 252), version: 12 }) })
    await screen.findByText('e252')
    expect(scroller().scrollTop).toBe(5000)
    const pill = screen.getByRole('button', { name: 'Latest 2 new entries' })
    fireEvent.click(pill)
    expect(scroller().scrollTop).toBe(102 * ROW - VIEW)
    expect(screen.queryByRole('button', { name: /Latest/ })).toBeNull()
    // At the end, new entries follow with no pill.
    act(() => s.streams[0].event('item', { ...at('e253', 253), version: 13 }))
    await screen.findByText('e253')
    expect(screen.queryByRole('button', { name: /Latest/ })).toBeNull()
  })

  it('the hat’s limit: the card in place of the button, “Load them anyway” for this turn, “Change the limit” to the hat', async () => {
    // Four entries of a running turn loaded, 246 more above, limit 4.
    const s = entriesServer(range(1, 250), { page: page => ({ ...page, limit: 4 }), hats: () => json([hat({ id: 'hat1', name: 'Work' })]), detail: () => json(detail('claude', { activity: 'running' })) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    // Opened with the newest 100 (the page's size), over the limit already.
    const card = await screen.findByRole('region', { name: 'History limit reached' })
    expect(card).toHaveTextContent('Limit reached: 4 entries per turn in Work')
    expect(card).toHaveTextContent('150 older entries of this turn are saved but not loaded. The agent keeps working, and new entries still appear below.')
    expect(screen.queryByRole('button', { name: /Load older entries/ })).toBeNull()
    // Scrolling up loads nothing.
    scrollTo(0)
    expect(s.entriesOf()).toHaveLength(1)
    expect(within(card).getByRole('link', { name: 'Change the limit' })).toHaveAttribute('href', '/settings/hats/hat1')
    fireEvent.click(within(card).getByRole('button', { name: 'Load them anyway' }))
    // Lifted for this turn, and the first page of them loads at once.
    expect(screen.queryByRole('region', { name: 'History limit reached' })).toBeNull()
    await screen.findByText('e51')
    expect(s.entriesOf()).toHaveLength(2)
    expect(screen.queryByRole('region', { name: 'History limit reached' })).toBeNull()
    // Then the button, and more on asking.
    fireEvent.click(older())
    await screen.findByText('e1')
    expect(s.entriesOf()).toHaveLength(3)
  })

  it('a page loaded by itself asks for no more than what is left to the limit, so the card comes at the limit', async () => {
    // The newest 100 of a turn of 250 loaded, limit 150: the next page is
    // the 50 left to the limit, not 100, and the card stands at 150.
    const s = entriesServer(range(1, 250), { page: page => ({ ...page, limit: 150 }), hats: () => json([hat({ id: 'hat1', name: 'Work' })]) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    expect(screen.queryByRole('region', { name: 'History limit reached' })).toBeNull()
    scrollTo(0)
    await screen.findByText('e101')
    expect(s.entriesOf().map(u => u.search)).toEqual(['?entries=100', '?entries=50&before=c151'])
    const card = await screen.findByRole('region', { name: 'History limit reached' })
    expect(card).toHaveTextContent('Limit reached: 150 entries per turn in Work')
    expect(card).toHaveTextContent('100 older entries of this turn are saved but not loaded.')
    expect(screen.queryByText('e100')).toBeNull()
    // Scrolling up loads nothing more.
    scrollTo(0)
    expect(s.entriesOf()).toHaveLength(2)
    // Lifted: whole pages again.
    fireEvent.click(within(card).getByRole('button', { name: 'Load them anyway' }))
    await screen.findByText('e1')
    expect(s.entriesOf().map(u => u.search)).toEqual(['?entries=100', '?entries=50&before=c151', '?entries=100&before=c101'])
  })

  it('a finished turn’s card does not say the agent keeps working, and new entries of a running one push the oldest behind it', async () => {
    const finished = entriesServer(range(1, 250), { page: page => ({ ...page, limit: 4, turn: { ...page.turn!, ended_at: '2026-10-02T11:00:00.000Z' } }) })
    const { unmount } = render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: finished.wrapper })
    const card = await screen.findByRole('region', { name: 'History limit reached' })
    expect(card).toHaveTextContent('150 older entries of this turn are saved but not loaded.')
    expect(card).not.toHaveTextContent('keeps working')
    unmount()
    // A window of 3 rows over 100 held: one new entry pushes one row
    // behind the card (never a row on screen: the window's start stays).
    const s = entriesServer(range(1, 250), { page: page => ({ ...page, limit: 100 }), detail: () => json(detail('claude', { activity: 'running' })) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={3} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    expect(shown()).toEqual(['e248', 'e249', 'e250'])
    // Rows held above the window: the way up is the button first.
    expect(older()).toBeInTheDocument()
    act(() => s.streams[0].event('item', { ...at('e251', 251), version: 11 }))
    await screen.findByText('e251')
    expect(shown()).toEqual(['e248', 'e249', 'e250', 'e251'])
    // Reveal everything held down to the card: 97 rows, then the card.
    for (let i = 0; i < 40 && screen.queryByRole('button', { name: /Load older entries/ }); i++) fireEvent.click(older())
    const card2 = await screen.findByRole('region', { name: 'History limit reached' })
    expect(card2).toHaveTextContent('151 older entries of this turn are saved but not loaded.')
    expect(screen.queryByText('e151')).toBeNull()
    expect(screen.getByText('e152')).toBeInTheDocument()
  })

  it('a turn loaded whole that grows past the limit reaches it: rows above the window go behind the card, none on screen', async () => {
    // Ten entries of a running turn, whole, limit 20: thirty more come.
    const s = entriesServer(range(1, 10), { page: page => ({ ...page, limit: 20 }), hats: () => json([hat({ id: 'hat1', name: 'Work' })]), detail: () => json(detail('claude', { activity: 'running' })) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={3} />, { wrapper: s.wrapper })
    await screen.findByText('e10')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    expect(shown()).toEqual(['e8', 'e9', 'e10'])
    expect(older()).toBeInTheDocument()
    expect(screen.queryByRole('region', { name: 'History limit reached' })).toBeNull()
    act(() => { for (let n = 11; n <= 40; n++) s.streams[0].event('item', { ...at(`e${n}`, n), version: n }, `e1:${n}`) })
    await screen.findByText('e40')
    // Nothing on screen went: the rows shown stay, the new ones below them.
    expect(shown().slice(0, 3)).toEqual(['e8', 'e9', 'e10'])
    expect(shown()).toHaveLength(33)
    const card = await screen.findByRole('region', { name: 'History limit reached' })
    expect(card).toHaveTextContent('Limit reached: 20 entries per turn in Work')
    expect(card).toHaveTextContent('7 older entries of this turn')
    expect(screen.queryByRole('button', { name: /Load older entries/ })).toBeNull()
    expect(screen.queryByText('e7')).toBeNull()
    // Lifted: the rows behind the card are the way up again, three at a
    // time here; nothing is loaded, the turn is whole.
    fireEvent.click(within(card).getByRole('button', { name: 'Load them anyway' }))
    expect(screen.queryByRole('region', { name: 'History limit reached' })).toBeNull()
    for (let i = 0; i < 10 && !screen.queryByText('e1'); i++) fireEvent.click(older())
    expect(screen.getByText('e1')).toBeInTheDocument()
    expect(s.entriesOf()).toHaveLength(1)
  })

  it('a turn that began in the open view reaches the limit too: the rows above the window go behind the card, none on screen', async () => {
    // A whole turn of ten, limit 20: a new turn begins and grows to thirty.
    const s = entriesServer(range(1, 10), { page: page => ({ ...page, limit: 20 }), hats: () => json([hat({ id: 'hat1', name: 'Work' })]), detail: () => json(detail('claude', { activity: 'running' })) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={3} />, { wrapper: s.wrapper })
    await screen.findByText('e10')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    act(() => { for (let n = 11; n <= 40; n++) s.streams[0].event('item', { ...at(`f${n}`, n, 't2'), version: n }, `e1:${n}`) })
    await screen.findByText('f40')
    // Nothing on screen went: the rows shown stay, the new turn below them.
    expect(shown().slice(0, 3)).toEqual(['e8', 'e9', 'e10'])
    expect(shown()).toHaveLength(33)
    const card = await screen.findByRole('region', { name: 'History limit reached' })
    expect(card).toHaveTextContent('Limit reached: 20 entries per turn in Work')
    // The rows above the window are behind the card: those of the turn before.
    expect(card).toHaveTextContent('7 older entries are saved but not loaded')
    expect(card).not.toHaveTextContent('of this turn')
    expect(card).toHaveTextContent('The agent keeps working')
    expect(screen.queryByRole('button', { name: /Load older entries/ })).toBeNull()
    expect(screen.queryByText('e7')).toBeNull()
    fireEvent.click(within(card).getByRole('button', { name: 'Load them anyway' }))
    expect(screen.queryByRole('region', { name: 'History limit reached' })).toBeNull()
    for (let i = 0; i < 20 && !screen.queryByText('e1'); i++) fireEvent.click(older())
    expect(screen.getByText('e1')).toBeInTheDocument()
    expect(s.entriesOf()).toHaveLength(1)
  })

  it('with two turns over the limit, the card is the newer one’s: the older turn is behind it too', async () => {
    // A whole turn of 25 (limit 20), then a new turn of 30.
    const s = entriesServer(range(1, 25), { page: page => ({ ...page, limit: 20 }), hats: () => json([hat({ id: 'hat1', name: 'Work' })]) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={3} />, { wrapper: s.wrapper })
    await screen.findByText('e25')
    await waitFor(() => expect(s.streams).toHaveLength(1))
    expect(shown()).toEqual(['e23', 'e24', 'e25'])
    act(() => { for (let n = 26; n <= 55; n++) s.streams[0].event('item', { ...at(`f${n}`, n, 't2'), version: n }, `e1:${n}`) })
    await screen.findByText('f55')
    const card = await screen.findByRole('region', { name: 'History limit reached' })
    // All 22 rows above the window are behind the card: 10 of the new turn's excess would be, were it alone, and the 25 before it.
    expect(card).toHaveTextContent('22 older entries are saved but not loaded')
    expect(shown().slice(0, 3)).toEqual(['e23', 'e24', 'e25'])
    fireEvent.click(within(card).getByRole('button', { name: 'Load them anyway' }))
    // Lifted for the new turn, the held rows are the way up again, down to
    // the older turn's own card: it is over the limit too.
    expect(screen.queryByRole('region', { name: 'History limit reached' })).toBeNull()
    for (let i = 0; i < 10 && !screen.queryByRole('region', { name: 'History limit reached' }); i++) fireEvent.click(older())
    const next = screen.getByRole('region', { name: 'History limit reached' })
    expect(next).toHaveTextContent('5 older entries of this turn are saved but not loaded')
    expect(screen.queryByText('e5')).toBeNull()
    expect(s.entriesOf()).toHaveLength(1)
  })

  it('a page loaded by itself is at most a page, under a limit far off too, and so is its retry', async () => {
    const s = entriesServer(range(1, 2500), { page: page => ({ ...page, limit: 1000 }), fail: { c2401: 500 } })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e2500')
    scrollTo(0)
    const retry = await screen.findByRole('button', { name: 'Try again' })
    expect(s.entriesOf().map(u => u.search)).toEqual(['?entries=100', '?entries=100&before=c2401'])
    fireEvent.click(retry)
    await waitFor(() => expect(s.entriesOf()).toHaveLength(3))
    expect(s.entriesOf()[2].search).toBe('?entries=100&before=c2401')
  })

  it('the newest entries and a waiting question are never hidden by the limit', async () => {
    const question = { ...at('question:p', 240), kind: 'question', pending_id: 'p', question_kind: 'permission', request: { type: 'permission', title: 'Write notes', options: [{ option_id: 'yes', name: 'Allow', option_kind: 'allow_once' }] }, answerable: true, state: 'open', answered: false } as Item
    const all = [...range(1, 239), question, ...range(241, 250)]
    const s = entriesServer(all, { page: page => ({ ...page, limit: 4 }), detail: () => json(detail('claude', { activity: 'running' })) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={4} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    // The window starts at the question that can be answered, above the tail.
    expect(screen.getByText('Write notes')).toBeInTheDocument()
    expect(shown()).toHaveLength(10)
  })

  it('the button is for the keyboard: it stays while the page loads and keeps the focus', async () => {
    const s = entriesServer(range(1, 250))
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    const button = older()
    button.focus()
    fireEvent.click(button)
    expect(button).toHaveAttribute('aria-busy', 'true')
    expect(screen.getByRole('status', { name: 'Loading older entries' })).toBeInTheDocument()
    await screen.findByText('e51')
    expect(document.activeElement).toBe(button)
    expect(button).not.toHaveAttribute('aria-busy')
    expect(screen.queryByRole('status', { name: 'Loading older entries' })).toBeNull()
  })

  it('a pinned question has a way to where it was asked, loading what lies between', async () => {
    const question = { ...at('question:p', 20, 't2'), kind: 'question', pending_id: 'p', question_kind: 'permission', request: { type: 'permission', title: 'Write notes', options: [{ option_id: 'yes', name: 'Allow', option_kind: 'allow_once' }] }, answerable: false, state: 'open', answered: false } as Item
    const all = [...range(1, 19, 't2'), question, ...range(21, 250)]
    const s = entriesServer(all, { page: page => (page.items.some(i => i.id === question.id) ? page : { ...page, pinned: [question] }) })
    render(<SessionView id={ID} prefetch={0} timing={FAST} tail={300} />, { wrapper: s.wrapper })
    await screen.findByText('e250')
    const pinned = screen.getByLabelText('Earlier questions')
    expect(within(pinned).getByText('Write notes')).toBeInTheDocument()
    fireEvent.click(within(pinned).getByRole('button', { name: 'Show in the transcript' }))
    await screen.findByText('e21')
    await waitFor(() => expect(screen.queryByLabelText('Earlier questions')).toBeNull())
    // A thousand at a time, then what is left: here one page covers it.
    expect(s.entriesOf().map(u => u.search)).toEqual(['?entries=100', '?entries=131&before=c151'])
    await waitFor(() => expect(document.activeElement?.getAttribute('data-item-id')).toBe('question:p'))
  })

  it('while the index is built the session opens by turns, and switches to entries with its rows in place', async () => {
    let building = 1
    const s = server({
      pages: [() => json(page(rows(10, 't5'), true))],
      entries: () => {
        if (building-- > 0) return json({ code: 'index_building', message: 'x' }, 503)
        return json(entryPage([...rows(10, 't5').slice(6).map((item, i) => ({ ...item, entry: 151 + i }))], { older: true, before: 'c151', turn: { group_id: 't5', entry: 1, text: 'x', started_at: '2026-10-02T10:00:00.000Z', entries_before: 150, entries: 160 } }))
      },
    })
    render(<SessionView id={ID} prefetch={0} timing={{ ...FAST, probeMs: () => 5 }} tail={4} />, { wrapper: s.wrapper })
    await screen.findByText('t5-9')
    expect(shown()).toEqual(['t5-6', 't5-7', 't5-8', 't5-9'])
    expect(scroller().scrollTop).toBe(4 * ROW - VIEW)
    // The probe came: the first shown row (t5-6) is in the page by
    // entries, so the view switched, its rows where they were; the six
    // rows held above, never shown, are the cursor's to bring back.
    await waitFor(() => expect(s.entriesOf()).toHaveLength(2))
    await waitFor(() => expect(screen.queryByText('t5-5')).toBeNull())
    expect(shown()).toEqual(['t5-6', 't5-7', 't5-8', 't5-9'])
    expect(scroller().scrollTop).toBe(4 * ROW - VIEW)
    // Older pages go by cursor now, not by turn.
    fireEvent.click(screen.getByRole('button', { name: /Load older entries/ }))
    await waitFor(() => expect(s.entriesOf()).toHaveLength(3))
    expect(s.entriesOf()[2].search).toBe('?entries=100&before=c151')
    expect(s.of(PAGE)).toHaveLength(1)
  })

  // The pages after the first, in the background (useHistoryPrefetch).
  describe('older pages in the background', () => {
    afterEach(() => { Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' }) })
    /** A server by entries over `all` that serves `size` entries a page
     *  (fewer when fewer are asked for), whatever the view asks; older
     *  pages by the cursor `c<entry>`, held, failed or dressed. */
    function prefetchServer(all: Item[], size: number, options: { fail?: Record<string, number>; hold?: Record<string, Promise<Response>>; page?: (page: EntryPage) => EntryPage; onOlder?: () => void } = {}) {
      const dress = options.page ?? (page => page)
      return server({
        pages: [() => json(page([message('legacy', 't9')], true))],
        entries: (url) => {
          const before = url.searchParams.get('before')
          const n = Math.min(size, Number(url.searchParams.get('entries')))
          if (before === null) return json(dress(entryPage(all.slice(-n))))
          options.onOlder?.()
          const held = options.hold?.[before]
          if (held) return held
          const fail = options.fail?.[before]
          if (fail !== undefined) return json({ code: 'x', message: 'x' }, fail)
          const to = Number(before.slice(1))
          return json(dress(entryPage(all.filter(item => item.entry! < to).slice(-n))))
        },
      })
    }
    /** The older pages asked for, as their queries. */
    const olderOf = (s: ReturnType<typeof server>) => s.entriesOf().filter(u => u.searchParams.has('before')).map(u => u.search)
    const settle = () => new Promise(r => setTimeout(r, 350))
    const composerBox = () => document.querySelector('.composer textarea') as HTMLTextAreaElement

    it('two more pages come once the first is shown, one at a time, all shown, the reader at the end and the focus kept', async () => {
      let shownAtFirstOlder = -1
      const s = prefetchServer(range(1, 20), 5, { onOlder: () => { if (shownAtFirstOlder < 0) shownAtFirstOlder = shown().length } })
      render(<SessionView id={ID} timing={FAST} tail={6} />, { wrapper: s.wrapper })
      await screen.findByText('e20')
      expect(shown()).toHaveLength(5)
      expect(olderOf(s)).toEqual([])
      expect(scroller().scrollTop).toBe(5 * ROW - VIEW)
      act(() => composerBox().focus())
      await screen.findByText('e11')
      // The first page was on screen before the next was asked for.
      expect(shownAtFirstOlder).toBe(5)
      await screen.findByText('e6')
      expect(olderOf(s)).toEqual(['?entries=100&before=c16', '?entries=100&before=c11'])
      // Every row that came is shown (the window grows with rows that go
      // in above one that showed everything), and the end is still the end.
      expect(shown()).toHaveLength(15)
      expect(scroller().scrollTop).toBe(15 * ROW - VIEW)
      expect(document.activeElement).toBe(composerBox())
      expect(older()).toHaveTextContent('Load older entries')
      // Two pages, no third.
      await act(settle)
      expect(olderOf(s)).toHaveLength(2)
    })

    it('while a page comes nothing says so, and a reader scrolled up stays at their row', async () => {
      const held = deferred<Response>()
      const s = prefetchServer(range(1, 24), 8, { hold: { c17: held.promise } })
      render(<SessionView id={ID} timing={FAST} tail={300} />, { wrapper: s.wrapper })
      await screen.findByText('e24')
      await waitFor(() => expect(olderOf(s)).toEqual(['?entries=100&before=c17']))
      scrollTo(400)
      // No spinner, no skeleton, nothing for a screen reader.
      expect(screen.queryByRole('status', { name: 'Loading older entries' })).toBeNull()
      expect(older()).toHaveTextContent('Load older entries')
      expect(older()).not.toHaveAttribute('aria-busy')
      await act(async () => { held.resolve(json(entryPage(range(9, 16)))) })
      await screen.findByText('e9')
      // Eight rows went in above: the row in view stays where it was.
      expect(scroller().scrollTop).toBe(400 + 8 * ROW)
      await screen.findByText('e1')
      expect(scroller().scrollTop).toBe(400 + 16 * ROW)
      expect(screen.queryByRole('button', { name: /Load older entries|Loading…/ })).toBeNull()
    })

    it('a page that fails in the background shows no error, and the way up works as before', async () => {
      const fail: Record<string, number> = { c17: 500 }
      const s = prefetchServer(range(1, 24), 8, { fail })
      render(<SessionView id={ID} timing={FAST} tail={300} />, { wrapper: s.wrapper })
      await screen.findByText('e24')
      await waitFor(() => expect(olderOf(s)).toHaveLength(1))
      await act(settle)
      expect(screen.queryByText('Could not load older entries.')).toBeNull()
      expect(screen.queryByRole('button', { name: 'Try again' })).toBeNull()
      expect(older()).toHaveTextContent('Load older entries')
      // Nothing asked again by itself.
      expect(olderOf(s)).toHaveLength(1)
      delete fail.c17
      scrollTo(0)
      await screen.findByText('e9')
      expect(olderOf(s)).toEqual(['?entries=100&before=c17', '?entries=100&before=c17'])
    })

    it('a reader who scrolls up while a page comes gets that page as theirs: one request, their spinner', async () => {
      const held = deferred<Response>()
      const s = prefetchServer(range(1, 24), 8, { hold: { c17: held.promise } })
      render(<SessionView id={ID} timing={FAST} tail={300} />, { wrapper: s.wrapper })
      await screen.findByText('e24')
      await waitFor(() => expect(olderOf(s)).toHaveLength(1))
      scrollTo(0)
      await waitFor(() => expect(older()).toHaveTextContent('Loading…'))
      expect(screen.getByRole('status', { name: 'Loading older entries' })).toBeInTheDocument()
      expect(olderOf(s)).toHaveLength(1)
      await act(async () => { held.resolve(json(entryPage(range(9, 16)))) })
      await screen.findByText('e9')
      expect(scroller().scrollTop).toBe(8 * ROW)
      // The run goes on: the second page still comes by itself.
      await screen.findByText('e1')
      expect(olderOf(s)).toHaveLength(2)
    })

    it('a hidden tab reads nothing until it is shown again', async () => {
      Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' })
      const s = prefetchServer(range(1, 24), 8)
      render(<SessionView id={ID} timing={FAST} tail={300} />, { wrapper: s.wrapper })
      await screen.findByText('e24')
      await act(settle)
      expect(olderOf(s)).toEqual([])
      Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' })
      act(() => { document.dispatchEvent(new Event('visibilitychange')) })
      await screen.findByText('e9')
      await screen.findByText('e1')
      expect(olderOf(s)).toHaveLength(2)
    })

    it('within the hat’s limit: a page asks for what is left to it, and none comes past the limit', async () => {
      const s = prefetchServer(range(1, 24), 8, { page: p => ({ ...p, limit: 12 }) })
      render(<SessionView id={ID} timing={FAST} tail={300} />, { wrapper: s.wrapper })
      await screen.findByText('e24')
      await screen.findByText('e13')
      expect(olderOf(s)).toEqual(['?entries=4&before=c17'])
      await act(settle)
      expect(olderOf(s)).toHaveLength(1)
      expect(shown()).toHaveLength(12)
      expect(screen.getByRole('region', { name: 'History limit reached' })).toHaveTextContent('Limit reached: 12 entries per turn')
    })

    it('by turns while the index is built nothing comes in the background; once by entries, the pages do', async () => {
      let building = 1
      const s = server({
        pages: [() => json(page(rows(10, 't5'), true))],
        entries: (url) => {
          if (url.searchParams.has('before')) return json(entryPage(rows(4, 't4').map((item, i) => ({ ...item, entry: 147 + i })), { older: false, before: undefined, turn: { group_id: 't4', entry: 147, text: 'x', started_at: '2026-10-02T10:00:00.000Z', entries_before: 0, entries: 4 } }))
          if (building-- > 0) return json({ code: 'index_building', message: 'x' }, 503)
          return json(entryPage([...rows(10, 't5').slice(6).map((item, i) => ({ ...item, entry: 151 + i }))], { older: true, before: 'c151', turn: { group_id: 't5', entry: 1, text: 'x', started_at: '2026-10-02T10:00:00.000Z', entries_before: 150, entries: 160 } }))
        },
      })
      // A window of four: its first row is in the page by entries, so the
      // view switches once the probe comes.
      render(<SessionView id={ID} timing={{ ...FAST, probeMs: () => 5 }} tail={4} />, { wrapper: s.wrapper })
      await screen.findByText('t5-9')
      await waitFor(() => expect(s.entriesOf()).toHaveLength(2))
      await screen.findByText('t4-0')
      expect(shown()).toEqual(['t4-0', 't4-1', 't4-2', 't4-3', 't5-6', 't5-7', 't5-8', 't5-9'])
      expect(s.entriesOf().map(u => u.search)).toEqual(['?entries=100', '?entries=100', '?entries=100&before=c151'])
      // No page by turns was ever read in the background.
      expect(s.of(PAGE)).toHaveLength(1)
    })

    it('a resync starts one more run of two pages, and no more', async () => {
      const s = prefetchServer(range(1, 40), 8)
      render(<SessionView id={ID} timing={FAST} tail={300} />, { wrapper: s.wrapper })
      await screen.findByText('e40')
      await screen.findByText('e17')
      expect(olderOf(s)).toEqual(['?entries=100&before=c33', '?entries=100&before=c25'])
      act(() => s.streams[0].send('event: resync_required\ndata: {}\n\n'))
      await waitFor(() => expect(s.entriesOf().filter(u => !u.searchParams.has('before'))).toHaveLength(2))
      await waitFor(() => expect(olderOf(s)).toHaveLength(4), { timeout: 3000 })
      await act(settle)
      expect(olderOf(s)).toEqual(['?entries=100&before=c33', '?entries=100&before=c25', '?entries=100&before=c33', '?entries=100&before=c25'])
      expect(shown()).toHaveLength(24)
    })
  })
})
