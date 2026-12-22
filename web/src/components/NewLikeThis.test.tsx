import type { ComponentProps } from 'react'
import { act, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { json, routed } from '../test-stream'
import { navigate } from '../router'
import SessionMenu from './SessionMenu'
import SessionRowView from './SessionRow'
import SessionListActions from './SessionListActions'
import { catalogOf } from '../screens/test-session'
import SessionView from '../screens/Session'
import { FAST, sessionServer } from '../screens/test-session'
import { forgetAllDrafts, loadDraft } from '../lib/drafts'
import { readStartNotice, startNoticeText } from '../lib/start'
import { useNewLikeThis } from '../hooks/useNewLikeThis'
import type { SessionSummary } from '../generated/view'

const config = { model: 'b', mode: 'plan', axes: { effort: 'high', fast: false } }
const source: SessionSummary = { session_id: 'source/a', host_id: 'host', agent: 'claude', cwd: '/work', hat_id: 'hat', lifecycle: 'closed', presumed_parked: false, created_at: '', last_event_at: '', question_waits: false, operator_attention: 0, parent_handled_questions: 0 }
function SessionRow(props: ComponentProps<typeof SessionRowView>) {
  return <SessionListActions sessions={new Map([[props.session.session_id, props.session]])} hosts={null} onRemoved={() => {}}><SessionRowView {...props} /></SessionListActions>
}
const options = [
  ...catalogOf('new').config_options.map(option => ({ ...option as object, currentValue: 'b' })),
  ...[['mode', 'plan'], ['effort', 'high']].map(([id, value]) => ({ id, category: id === 'mode' ? 'mode' : 'thought_level', type: 'select', name: id, currentValue: value, options: [{ value, name: value }] })),
  { id: 'fast', name: 'Fast', type: 'boolean', currentValue: false },
]
type Call = { method: string; path: string }
function server(post: () => Response | Promise<Response> = () => json({ session_id: 'new/a', hat_id: 'hat', config }, 202), actual = config, extra?: (call: Call) => Response | Promise<Response> | undefined) {
  return routed(call => {
    const taken = extra?.(call)
    if (taken) return taken
    if (call.method === 'POST') return post()
    if (call.path.endsWith('/idle-hold')) return json({ pinned: false, held: false, family_active: false, notices_pending: false })
    if (call.path.endsWith('/catalog')) return json({ session_id: 'new/a', config_options: options, commands: [], ...actual })
    if (call.path.startsWith('/api/view/')) return json({ items: [], older: false, epoch: 'e', revision: 0 })
    return json({ session_id: 'new/a', hat_id: 'hat', lifecycle: 'active' })
  })
}
beforeEach(() => { sessionStorage.clear(); localStorage.clear(); navigate('/sessions') })

describe('New like this', () => {
  it('starts from the header menu with one action and opens the new session without a prompt', async () => {
    const s = server()
    render(<SessionMenu id="source/a" lifecycle="active" canPark={false} onDeleted={vi.fn()} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
    expect(location.search).toBe('?focus=prompt')
    expect(s.calls.filter(c => c.method === 'POST')).toEqual([expect.objectContaining({ path: '/api/sessions/source%2Fa/new-like-this' })])
    expect(s.fetch.mock.calls.find(c => c[1]?.method === 'POST')?.[1]?.body).toBeUndefined()
  })
  it('opens the same action from a list ellipsis and a context click without opening the source', async () => {
    const s = server()
    const r = render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    const trigger = screen.getByRole('button', { name: 'Session actions' })
    expect(screen.getByRole('link')).not.toContainElement(trigger)
    fireEvent.click(trigger)
    expect(screen.getByRole('button', { name: 'Rename' })).toHaveFocus()
    fireEvent.keyDown(screen.getByRole('button', { name: 'New like this' }), { key: 'Escape' })
    expect(trigger).toHaveFocus()
    fireEvent.contextMenu(r.container.querySelector('.sess-item')!)
    expect(location.pathname).toBe('/sessions')
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
  })
  it('prevents double creation while start is pending', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    render(<SessionMenu id="source/a" lifecycle="active" canPark={false} onDeleted={vi.fn()} />, { wrapper: s.wrapper })
    const trigger = screen.getByRole('button', { name: 'Session actions' })
    fireEvent.click(trigger)
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    expect(screen.getByRole('button', { name: 'Start session' })).toBeDisabled()
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
    await act(async () => finish(json({ session_id: 'new/a', hat_id: 'hat', config }, 202)))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
  })
  it('dismisses the list menu when the viewport resizes', () => {
    const s = server()
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    const trigger = screen.getByRole('button', { name: 'Session actions' })
    fireEvent.click(trigger)
    expect(screen.getByRole('button', { name: 'New like this' })).toBeVisible()
    fireEvent(window, new Event('resize'))
    expect(screen.queryByRole('button', { name: 'New like this' })).not.toBeInTheDocument()
    expect(trigger).toHaveAttribute('aria-expanded', 'false')
  })
  it('shows a hat mismatch without navigation or another start', async () => {
    const s = server(() => json({ code: 'hat_mismatch', message: 'Changed' }, 409))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('different hat')
    expect(location.pathname).toBe('/sessions')
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
  })
  it('opens the known session on uncertain delivery without retrying', async () => {
    const s = server(() => json({ code: 'delivery_unknown', message: 'Disconnected', session_id: 'new/a' }, 503))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
    expect(new URLSearchParams(location.search).get('notice')).toBe('start_unknown')
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
  })
  it('keeps the first message as the draft of a session whose delivery is unknown', async () => {
    const s = server(() => json({ code: 'delivery_unknown', message: 'Disconnected', session_id: 'new/a' }, 503))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.change(screen.getByLabelText('First message, optional'), { target: { value: 'Carry on from here' } })
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
    expect(new URLSearchParams(location.search).get('notice')).toBe('start_unknown_draft')
    expect(loadDraft('new/a')).toBe('Carry on from here')
  })
  it('does not navigate when the dialog was closed while the start was pending', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(finish).toBeDefined())
    fireEvent.click(screen.getByRole('button', { name: 'Close' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await act(async () => { finish(json({ session_id: 'new/a', hat_id: 'hat', config }, 202)) })
    await new Promise(resolve => setTimeout(resolve, 50))
    expect(location.pathname).toBe('/sessions')
  })
  it('keeps the first message as the draft when the dialog was closed while the start was pending', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.change(screen.getByLabelText('First message, optional'), { target: { value: 'Carry on from here' } })
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(finish).toBeDefined())
    fireEvent.click(screen.getByRole('button', { name: 'Close' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await act(async () => { finish(json({ session_id: 'new/a', hat_id: 'hat', config }, 202)) })
    await new Promise(resolve => setTimeout(resolve, 50))
    expect(location.pathname).toBe('/sessions')
    expect(loadDraft('new/a')).toBe('Carry on from here')
    // The session was made; nothing was sent to it.
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
  })
  // The first message goes out after the start is confirmed. A dialog closed
  // meanwhile (or a view left) may not navigate once it lands; the message
  // stays the new session's draft whenever it was not delivered.
  const sending = () => {
    let finish!: (response: Response) => void
    const s = server(undefined, config, call => call.method === 'POST' && call.path.endsWith('/prompt') ? new Promise<Response>(resolve => { finish = resolve }) : undefined)
    const begin = async () => {
      render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
      fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
      fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
      fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
      fireEvent.change(screen.getByLabelText('First message, optional'), { target: { value: 'Carry on from here' } })
      fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
      await waitFor(() => expect(finish).toBeDefined())
    }
    const close = async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Close' }))
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    }
    const answer = async (response: Response) => {
      await act(async () => { finish(response) })
      await new Promise(resolve => setTimeout(resolve, 50))
    }
    return { s, begin, close, answer }
  }
  it('does not navigate when the dialog was closed while the first message was being sent', async () => {
    const { begin, close, answer } = sending()
    await begin()
    await close()
    navigate('/work')
    await answer(json({ delivered: true }, 200))
    expect(location.pathname).toBe('/work')
    expect(loadDraft('new/a')).toBe('')
  })
  it('keeps the first message as the draft when its sending fails after the dialog was closed', async () => {
    const { begin, close, answer } = sending()
    await begin()
    await close()
    await answer(json({ code: 'host_offline', message: 'Host offline' }, 503))
    expect(location.pathname).toBe('/sessions')
    expect(loadDraft('new/a')).toBe('Carry on from here')
  })
  it('does not keep the first message after signing out while it was being sent', async () => {
    const { begin, answer } = sending()
    await begin()
    forgetAllDrafts()
    await answer(json({ code: 'host_offline', message: 'Host offline' }, 503))
    expect(location.pathname).toBe('/sessions')
    expect(loadDraft('new/a')).toBe('')
  })
  it('keeps the first message as the draft when the settings were not confirmed after the dialog was closed', async () => {
    let finish!: (response: Response) => void
    const s = server(undefined, config, call => call.path.endsWith('/catalog') ? new Promise<Response>(resolve => { finish = resolve }) : undefined)
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.change(screen.getByLabelText('First message, optional'), { target: { value: 'Carry on from here' } })
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(finish).toBeDefined())
    fireEvent.click(screen.getByRole('button', { name: 'Close' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await act(async () => { finish(json({ session_id: 'new/a', config_options: options, commands: [], ...config, model: 'a' })) })
    await new Promise(resolve => setTimeout(resolve, 50))
    expect(location.pathname).toBe('/sessions')
    expect(loadDraft('new/a')).toBe('Carry on from here')
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
  })
  it('keeps the first message as the draft of a session whose delivery is unknown after the dialog was closed', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.change(screen.getByLabelText('First message, optional'), { target: { value: 'Carry on from here' } })
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(finish).toBeDefined())
    fireEvent.click(screen.getByRole('button', { name: 'Close' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await act(async () => { finish(json({ code: 'delivery_unknown', message: 'Disconnected', session_id: 'new/a' }, 503)) })
    await new Promise(resolve => setTimeout(resolve, 50))
    expect(location.pathname).toBe('/sessions')
    expect(loadDraft('new/a')).toBe('Carry on from here')
  })
  it('keeps a clamped setting visible as a settings notice without claiming a saved prompt', async () => {
    const s = server(undefined, { ...config, model: 'a' })
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
    expect(new URLSearchParams(location.search).get('notice')).toBe('settings_unconfirmed')
    expect(startNoticeText(readStartNotice(location.search, 'new/a')!)).toContain('Model: B')
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
  })
  it('does not navigate after leaving the source while start is pending', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    const r = render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    r.unmount(); navigate('/hosts')
    await act(async () => finish(json({ session_id: 'new/a', hat_id: 'hat', config }, 202)))
    expect(location.pathname).toBe('/hosts')
  })
  it('admits only one start before React renders the pending state', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    const hook = renderHook(() => useNewLikeThis('source/a'), { wrapper: s.wrapper })
    act(() => { void hook.result.current.start(); void hook.result.current.start() })
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
    await act(async () => finish(json({ session_id: 'new/a', hat_id: 'hat', config }, 202)))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
  })
  it('keeps a newer navigation when the initiating view remains mounted', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    navigate('/hosts')
    await act(async () => finish(json({ session_id: 'new/a', hat_id: 'hat', config }, 202)))
    expect(location.pathname).toBe('/hosts')
  })
  it.each([
    ['start', 'app'], ['confirmation', 'app'], ['start', 'history'], ['confirmation', 'history'],
  ])('does not revive a pending %s after leaving and returning through %s navigation', async (phase, navigation) => {
    let finish!: (response: Response) => void
    const delayed = new Promise<Response>(resolve => { finish = resolve })
    const created = () => json({ session_id: 'new/a', hat_id: 'hat', config }, 202)
    const catalog = () => json({ session_id: 'new/a', config_options: options, commands: [], ...config })
    const s = routed(call => {
      if (call.method === 'POST') return phase === 'start' ? delayed : created()
      if (call.path.endsWith('/catalog')) return phase === 'confirmation' ? delayed : catalog()
      if (call.path.startsWith('/api/view/')) return json({ items: [], older: false, epoch: 'e', revision: 0 })
      return json({ session_id: 'new/a', hat_id: 'hat', lifecycle: 'active' })
    })
    const hook = renderHook(() => useNewLikeThis('source/a'), { wrapper: s.wrapper })
    act(() => { void hook.result.current.start() })
    await waitFor(() => expect(s.calls.some(call => phase === 'start' ? call.method === 'POST' : call.path.endsWith('/catalog'))).toBe(true))
    act(() => {
      for (const to of ['/sessions?search=1', '/sessions']) {
        if (navigation === 'app') navigate(to)
        else { history.replaceState(null, '', to); window.dispatchEvent(new PopStateEvent('popstate')) }
      }
    })
    await act(async () => finish(phase === 'start' ? created() : catalog()))
    await waitFor(() => expect(hook.result.current.busy).toBe(false))
    expect(location.pathname + location.search).toBe('/sessions')
    if (phase === 'start') expect(s.calls.filter(call => call.method === 'GET')).toHaveLength(0)
  })
  it('does not navigate or confirm a session after signing out while start is pending', async () => {
    let finish!: (response: Response) => void
    const s = server(() => new Promise(resolve => { finish = resolve }))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    forgetAllDrafts()
    await act(async () => finish(json({ session_id: 'new/a', hat_id: 'hat', config }, 202)))
    expect(location.pathname).toBe('/sessions')
    // The dialog read its source; nothing read the new session.
    expect(s.calls.filter(c => c.method === 'GET' && c.path.includes('new%2Fa'))).toHaveLength(0)
  })
  it('opens a known failed start without retrying or claiming that a first prompt was kept', async () => {
    const s = server(() => json({ code: 'config_failed', message: 'Model removed', session_id: 'new/a' }, 502))
    render(<SessionRow session={source} now={0} selected={false} />, { wrapper: s.wrapper })
    fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
    fireEvent.click(screen.getByRole('button', { name: 'New like this' }))
    fireEvent.click(await screen.findByRole('radio', { name: 'In the same folder' }))
    fireEvent.click(screen.getByRole('button', { name: 'Start session' }))
    await waitFor(() => expect(location.pathname).toBe('/sessions/new%2Fa'))
    expect(startNoticeText(readStartNotice(location.search, 'new/a')!)).not.toMatch(/draft|waits as/)
    expect(s.calls.filter(c => c.method === 'POST')).toHaveLength(1)
  })
  it('focuses the empty composer after opening the created session and cleans the focus flag', async () => {
    navigate('/sessions/new?focus=prompt')
    const s = sessionServer()
    render(<SessionView id="new" timing={FAST} />, { wrapper: s.wrapper })
    await waitFor(() => expect(screen.getByRole('textbox', { name: 'Prompt' })).toHaveFocus())
    expect(screen.getByRole('textbox', { name: 'Prompt' })).toHaveValue('')
    expect(location.search).toBe('')
    expect(s.changes()).toHaveLength(0)
  })
})
