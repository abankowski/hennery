import { act, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from './App'
import { heldFor, hold } from './lib/attachments'
import { sendingFor, track } from './lib/sending'
import { FULL, GATEWAY, json, stubServer } from './test-server'
import { useActionSnapshot } from './app-actions'
vi.mock('./screens/settings/Agent', () => ({ default: ({ agent }: { agent: string }) => <h1>{agent} entry point</h1> }))
vi.mock('./components/CommandHost', () => ({ default: () => {
  const actions = useActionSnapshot()
  return <output aria-label="Claude action availability">{String(actions?.get('open-claude')?.enabled ?? false)}</output>
} }))

function at(path: string) {
  history.replaceState(null, '', path)
}

afterEach(() => {
  at('/')
  sessionStorage.clear()
})

describe('the shell', () => {
  it('shows every view of the whole cockpit, the current one marked', async () => {
    at('/hosts')
    const server = stubServer({ 'GET /api/capabilities': json(200, { ...FULL, features: ['session_defaults'] }) })
    render(<App fetchImpl={server.fetch} />)
    const rail = await screen.findByRole('complementary', { name: 'Views' })
    const names = within(rail)
      .getAllByRole('link')
      .filter(a => a.classList.contains('nav-item'))
      .map((a) => a.textContent?.trim())
    expect(names).toEqual(['Needs you', 'Sessions', 'New session', 'Settings'])
    expect(within(rail).getByRole('link', { name: 'Settings' })).toHaveAttribute('aria-current', 'page')
    expect(within(rail).getByRole('link', { name: 'Back to sessions' })).toHaveAttribute('href', '/sessions')
    // The old address lands on the page under Settings, whose menu marks it.
    await waitFor(() => expect(location.pathname).toBe('/settings/hosts'))
    const menu = screen.getByRole('navigation', { name: 'Settings' })
    // No hat answered: the Hats group holds only New hat, a button.
    expect(within(menu).getAllByRole('link').map((a) => a.textContent?.trim())).toEqual(['Account', 'This browser', 'Claude', 'Codex', 'Grok', 'Usage', 'Hosts', 'MCP servers', 'Connected apps', 'Session limits', 'Worktrees', 'Collector'])
    expect(within(menu).getByRole('button', { name: 'New hat' })).toBeInTheDocument()
    expect(within(menu).getByRole('link', { name: 'Hosts' })).toHaveAttribute('aria-current', 'page')
    const tabs = screen.getByRole('navigation', { name: 'Primary navigation' })
    expect(within(tabs).getAllByRole('link').map((a) => a.textContent)).toEqual(['Needs you', 'Sessions', 'New', 'Hosts', 'More'])
  })

  it('shows only MCP and Settings in gateway mode, and no other view', async () => {
    at('/hosts')
    const server = stubServer({ 'GET /api/capabilities': json(200, GATEWAY) })
    render(<App fetchImpl={server.fetch} />)
    const rail = await screen.findByRole('complementary', { name: 'Views' })
    expect(within(rail).getAllByRole('link').filter(a => a.classList.contains('nav-item')).map((a) => a.textContent?.trim())).toEqual(['MCP servers', 'Settings'])
    expect(within(rail).queryByRole('link', { name: 'Back to sessions' })).toBeNull()
    const tabs = screen.getByRole('navigation', { name: 'Primary navigation' })
    expect(within(tabs).getAllByRole('link').map((a) => a.textContent)).toEqual(['MCP servers', 'More'])
    expect(screen.getByText('This view is not part of this deployment.')).toBeInTheDocument()
  })

  it('ignores features it does not know', async () => {
    at('/settings')
    const server = stubServer({ 'GET /api/capabilities': json(200, { mode: 'full', features: ['from_the_future'] }) })
    render(<App fetchImpl={server.fetch} />)
    expect(await screen.findByRole('heading', { name: 'Account' })).toBeInTheDocument()
  })

  it('moves between views without reloading, and follows the back button', async () => {
    at('/sessions')
    const server = stubServer({ 'GET /api/capabilities': json(200, FULL) })
    render(<App fetchImpl={server.fetch} />)
    const rail = await screen.findByRole('complementary', { name: 'Views' })
    await userEvent.click(within(rail).getByRole('link', { name: 'Settings' }))
    expect(location.pathname).toBe('/settings')
    await userEvent.click(within(await screen.findByRole('navigation', { name: 'Settings' })).getByRole('link', { name: 'Session limits' }))
    expect(location.pathname).toBe('/settings/limits')
    expect(await screen.findByRole('heading', { name: 'Session limits' })).toBeInTheDocument()
    act(() => {
      history.back()
    })
    await waitFor(() => expect(location.pathname).toBe('/settings'))
    act(() => {
      history.back()
    })
    await waitFor(() => expect(location.pathname).toBe('/sessions'))
    await waitFor(() => expect(screen.getByRole('heading', { name: 'Sessions' })).toBeInTheDocument())
    expect(server.sent.filter((s) => s.path === '/api/capabilities')).toHaveLength(1)
  })

  it('opens a session by its link, and renders its id as text', async () => {
    at('/sessions/%3Cb%3Ex%3C%2Fb%3E')
    const server = stubServer({ 'GET /api/capabilities': json(200, FULL) })
    render(<App fetchImpl={server.fetch} />)
    // The view shows the id while it loads, and on the page of an address
    // no session has (this stub has none): text either way.
    await waitFor(() => expect(screen.getByText('<b>x</b>')).toBeInTheDocument())
    expect(document.querySelector('b')).toBeNull()
    // The session view, not a placeholder: this stub knows no session.
    expect(await screen.findByRole('heading', { name: 'No session at this address' })).toBeInTheDocument()
  })

  it('goes from / to /sessions', async () => {
    at('/')
    const server = stubServer({ 'GET /api/capabilities': json(200, FULL) })
    render(<App fetchImpl={server.fetch} />)
    await waitFor(() => expect(location.pathname).toBe('/sessions'))
  })

  it('says an unknown path is not found', async () => {
    at('/no/such/page')
    const server = stubServer({ 'GET /api/capabilities': json(200, FULL) })
    render(<App fetchImpl={server.fetch} />)
    expect(await screen.findByRole('heading', { name: 'No page here' })).toBeInTheDocument()
    expect(screen.getByText('/no/such/page')).toBeInTheDocument()
    expect(screen.getByRole('link', { name: 'All sessions' })).toHaveAttribute('href', '/sessions')
  })

  it('sends a signed-out browser to sign in, to come back afterwards', async () => {
    at('/hosts?x=1')
    const server = stubServer({
      'GET /api/capabilities': json(401, { code: 'unauthenticated', message: 'sign in' }),
      'POST /api/auth/passkeys/login/start': json(409, { code: 'no_passkeys', message: 'm' }),
    })
    render(<App fetchImpl={server.fetch} />)
    expect(await screen.findByRole('heading', { name: 'Sign in to Hennery' })).toBeInTheDocument()
    expect(location.pathname + location.search).toBe('/login?next=%2Fhosts%3Fx%3D1')
  })

  it('signs out, forgetting the images held for every draft', async () => {
    at('/more')
    hold('s1', { attachments: [{ n: 1, file: new File(['x'], 'a.png', { type: 'image/png' }) }], nextN: 2 })
    const server = stubServer({
      'GET /api/capabilities': json(200, FULL),
      'POST /api/auth/logout': new Response(null, { status: 204 }),
      'POST /api/auth/passkeys/login/start': json(409, { code: 'no_passkeys', message: 'm' }),
    })
    render(<App fetchImpl={server.fetch} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Sign out' }))
    await waitFor(() => expect(location.pathname).toBe('/login'))
    expect(server.sent.some((s) => s.method === 'POST' && s.path === '/api/auth/logout')).toBe(true)
    expect(heldFor('s1').attachments).toEqual([])
  })

  it('signs out, letting go of a send still in flight', async () => {
    at('/more')
    track('s1', () => new Promise<never>(() => {}), String)
    const server = stubServer({
      'GET /api/capabilities': json(200, FULL),
      'POST /api/auth/logout': new Response(null, { status: 204 }),
      'POST /api/auth/passkeys/login/start': json(409, { code: 'no_passkeys', message: 'm' }),
    })
    render(<App fetchImpl={server.fetch} />)
    expect(sendingFor('s1')).toBeDefined()
    await userEvent.click(await screen.findByRole('button', { name: 'Sign out' }))
    await waitFor(() => expect(location.pathname).toBe('/login'))
    expect(sendingFor('s1')).toBeUndefined()
  })

  it('signs out, forgetting every draft’s text and keeping the rest of sessionStorage', async () => {
    at('/more')
    sessionStorage.setItem('hennery.draft.s1', 'the token is in here')
    sessionStorage.setItem('hennery.draft.s2', 'and another')
    sessionStorage.setItem('hennery.hideClosed', '1')
    const server = stubServer({
      'GET /api/capabilities': json(200, FULL),
      'POST /api/auth/logout': new Response(null, { status: 204 }),
      'POST /api/auth/passkeys/login/start': json(409, { code: 'no_passkeys', message: 'm' }),
    })
    render(<App fetchImpl={server.fetch} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Sign out' }))
    await waitFor(() => expect(location.pathname).toBe('/login'))
    expect(sessionStorage.getItem('hennery.draft.s1')).toBeNull()
    expect(sessionStorage.getItem('hennery.draft.s2')).toBeNull()
    expect(sessionStorage.getItem('hennery.hideClosed')).toBe('1')
  })
})

it.each(['/needs-you', '/defaults', '/new', '/hats', '/sessions/one'])('gateway refuses %s without session/default/delegation reads', async path => {
  at(path)
  const server = stubServer({ 'GET /api/capabilities': json(200, GATEWAY) })
  render(<App fetchImpl={server.fetch} />)
  await screen.findByText('This view is not part of this deployment.', { exact: true })
  expect(server.sent.map(request => request.path)).toEqual(['/api/capabilities'])
})
it('More contains every configured destination and sign out', async () => {
  at('/more')
  const server = stubServer({ 'GET /api/capabilities': json(200, { ...FULL, features: ['session_defaults'] }) })
  render(<App fetchImpl={server.fetch} />)
  const nav = await screen.findByRole('navigation', { name: 'More navigation' })
  expect(within(nav).getAllByRole('link').map(link => link.getAttribute('href'))).toEqual(['/settings', '/settings/browser', '/settings/agents/claude', '/settings/agents/codex', '/settings/agents/grok', '/settings/usage', '/settings/hosts', '/settings/mcp', '/settings/apps', '/settings/limits', '/settings/worktrees', '/settings/collector'])
  expect(within(nav).getByRole('button', { name: 'New hat' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Sign out' })).toBeInTheDocument()
})
it('More lists Skills when the collector serves them', async () => {
  at('/more')
  const server = stubServer({ 'GET /api/capabilities': json(200, { ...FULL, features: ['session_defaults', 'skills'] }) })
  render(<App fetchImpl={server.fetch} />)
  const nav = await screen.findByRole('navigation', { name: 'More navigation' })
  expect(within(nav).getAllByRole('link').map(link => link.getAttribute('href'))).toEqual(['/settings', '/settings/browser', '/settings/agents/claude', '/settings/agents/codex', '/settings/agents/grok', '/settings/usage', '/settings/hosts', '/settings/mcp', '/settings/skills', '/settings/apps', '/settings/limits', '/settings/worktrees', '/settings/collector'])
})

it('disables the command entry until this deployment has an enabled provider', async () => {
  at('/more')
  render(<App fetchImpl={stubServer({ 'GET /api/capabilities': json(200, GATEWAY) }).fetch} />)
  const rail = await screen.findByRole('complementary', { name: 'Views' })
  expect(within(rail).getByRole('button', { name: 'Jump to' })).toBeDisabled()
})

it.each([false, true])('mounts an agent page only with its backend capability, and the old Defaults address lands on Claude: %s', async enabled => {
  at('/defaults?agent=codex&hat=hat-a')
  render(<App fetchImpl={stubServer({ 'GET /api/capabilities': json(200, { ...FULL, features: enabled ? ['session_defaults'] : [] }), 'GET /api/hats': json(200, []), 'GET /api/hosts': json(200, []) }).fetch} />)
  if (enabled) expect(await screen.findByRole('heading', { name: 'codex entry point' })).toBeInTheDocument()
  else {
    expect(await screen.findByRole('heading', { name: 'Codex' })).toBeInTheDocument()
    expect(screen.queryByRole('heading', { name: 'codex entry point' })).toBeNull()
  }
  expect(location.pathname + location.search).toBe('/settings/agents/codex?hat=hat-a')
  await waitFor(() => expect(screen.getByRole('status', { name: 'Claude action availability' })).toHaveTextContent(String(enabled)))
})
