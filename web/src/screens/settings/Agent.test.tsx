import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Client } from '../../api/client'
import { ClientContext } from '../../app-client'
import type { HatSessionDefaults, OwnerSessionDefaults } from '../../generated/protocol'
import { hat, host } from '../../test-fixtures'
import { catalog, select } from '../../test-launch-catalog'
import { json, stubServer, type Answer } from '../../test-server'
import AgentHat from './AgentHat'
import { open as openSettings, PERSONAL } from './hats-harness'

const media = (desktop: boolean) => vi.stubGlobal('matchMedia', () => ({ matches: desktop, addEventListener() {}, removeEventListener() {} }))
beforeEach(() => media(true))
afterEach(() => { vi.unstubAllGlobals(); history.replaceState(null, '', '/') })

const CATALOG = 'GET /api/hosts/host-1/runtime-catalog?agent=claude&cwd=%2Fhome%2Fu'
const record = (over: Partial<HatSessionDefaults> = {}): HatSessionDefaults => ({ hat_id: 'hat-a', agent: 'claude', revision: 7, config: { model: 'sonnet', axes: { fast: false } }, ...over })
const allRecord = (over: Partial<OwnerSessionDefaults> = {}): OwnerSessionDefaults => ({ agent: 'claude', revision: 0, config: {}, ...over })
const ALL = '/api/session-defaults?agent=claude'
function open(path: string, routes: Record<string, Answer | Answer[]> = {}, hosts = [host({ mcp_source_policies: { claude: ['managed_only', 'managed_plus_native'] } })]) {
  return openSettings(path, {
    'GET /api/hosts': json(200, hosts),
    'GET /api/hosts/host-1/projects': json(200, { home: '/home/u', recents_hat_id: 'hat-a', recents: [], items: [] }),
    [CATALOG]: json(200, catalog),
    'GET /api/hats/hat-a/session-defaults?agent=claude': json(200, record()),
    'GET /api/hats/hat-b/session-defaults?agent=claude': json(404, { code: 'not_found', message: 'none' }),
    [`GET ${ALL}`]: json(200, allRecord()),
    ...routes,
  }, ['session_defaults'])
}
const row = (name: string) => screen.getByRole('combobox', { name })

describe('the agent page', () => {
  it('offers the values for all hats as "Same as the host" rows, lists what each host uses, and counts own values on the tabs', async () => {
    open('/settings/agents/claude', { [`GET ${ALL}`]: json(200, allRecord({ revision: 2, config: { mode: 'plan' } })) })
    expect(await screen.findByRole('heading', { level: 1, name: 'Claude' })).toBeVisible()
    const form = await screen.findByRole('region', { name: 'Claude for all hats' })
    expect(within(form).getByRole('heading', { name: 'For all hats' })).toBeVisible()
    await waitFor(() => expect(row('Model')).toHaveValue(''))
    expect(within(row('Model')).getAllByRole('option')[0]).toHaveTextContent('opus (from the host)')
    expect(row('Permission mode')).toHaveValue('plan')
    expect(within(within(form).getByText('Permission mode').closest('.ag-row') as HTMLElement).getByText('Set here')).toBeVisible()
    const table = screen.getByRole('table', { name: 'What each host uses' })
    const laptop = (await within(table).findByRole('rowheader', { name: 'laptop' })).closest('tr') as HTMLElement
    await waitFor(() => expect(within(laptop).getAllByRole('cell').map(c => c.textContent)).toEqual(['opus', 'default', 'low', 'Off', 'On', 'Just now']))
    const tabs = screen.getByRole('navigation', { name: 'Where these settings apply' })
    expect(within(tabs).getByRole('link', { name: 'All hats 1 value for all hats' })).toHaveAttribute('aria-current', 'page')
    expect(await within(tabs).findByRole('link', { name: 'Personal 2 own values' })).toHaveAttribute('href', '/settings/agents/claude?hat=hat-a')
    expect(within(tabs).getByRole('link', { name: 'Work' })).toBeVisible()
    expect(screen.getByRole('list').textContent).toBe('HostAll hatsEach hatSession')
    expect(screen.getByRole('listitem', { current: 'step' })).toHaveTextContent('All hats')
  })
  it('saves the values for all hats with the revision it read, and keeps the edits on a conflict until a reload', async () => {
    const server = open('/settings/agents/claude', {
      [`GET ${ALL}`]: [json(200, allRecord({ revision: 3 })), json(200, allRecord({ revision: 4, config: { axes: { fast: true } } }))],
      [`PUT ${ALL}`]: [json(409, { code: 'defaults_changed', message: 'Reload required' }), json(200, allRecord({ revision: 5, config: { model: 'sonnet', axes: { fast: true } } }))],
    })
    await screen.findByRole('region', { name: 'Claude for all hats' })
    await waitFor(() => expect(row('Model')).toBeEnabled())
    await userEvent.selectOptions(row('Model'), 'sonnet')
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    expect(server.sent.filter(s => s.method === 'PUT').at(-1)).toMatchObject({ path: ALL, body: { revision: 3, config: { model: 'sonnet' } } })
    expect(await screen.findByRole('alert')).toHaveTextContent('These values changed elsewhere. Your edits are kept.')
    await userEvent.click(screen.getByRole('button', { name: 'Reload and review' }))
    await waitFor(() => expect(row('Fast mode')).toHaveValue('true'))
    expect(row('Model')).toHaveValue('sonnet')
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(server.sent.filter(s => s.method === 'PUT').at(-1)?.body).toEqual({ revision: 4, config: { model: 'sonnet', axes: { fast: true } } }))
    expect(await screen.findByText('Saved. New Claude sessions in every hat get it, unless the hat sets its own value.')).toBeVisible()
    const tabs = screen.getByRole('navigation', { name: 'Where these settings apply' })
    expect(within(tabs).getByRole('link', { name: 'All hats 2 values for all hats' })).toBeVisible()
  })
  it('shows a hat the values for all hats as what it gets without its own, and the result per host combines both', async () => {
    open('/settings/agents/claude?hat=hat-a', { [`GET ${ALL}`]: json(200, allRecord({ revision: 2, config: { mode: 'bypass', axes: { effort: 'high' } } })) })
    await waitFor(() => expect(row('Model')).toHaveValue('sonnet'))
    expect(within(row('Permission mode')).getAllByRole('option')[0]).toHaveTextContent('bypass (for all hats)')
    expect(within(row('effort')).getAllByRole('option')[0]).toHaveTextContent('high (for all hats)')
    const result = screen.getByRole('table', { name: 'Result per host' })
    const laptop = within(result).getByRole('rowheader', { name: 'laptop' }).closest('tr') as HTMLElement
    expect(within(laptop).getAllByRole('cell').map(c => c.textContent)).toEqual(['sonnet', 'bypass', 'high', 'Off', '—', 'v1', 'Agent default'])
  })
  it('shows a hat’s explicit v1 protocol as set here, over the protocol for all hats', async () => {
    open('/settings/agents/claude?hat=hat-a', {
      'GET /api/hats/hat-a/session-defaults?agent=claude': json(200, record({ config: { protocol: 'v1' } })),
      [`GET ${ALL}`]: json(200, allRecord({ revision: 2, config: { protocol: 'v2-v1' } })),
    })
    await waitFor(() => expect(row('Protocol (ACP)')).toHaveValue('v1'))
    expect(within(row('Protocol (ACP)')).getAllByRole('option')[0]).toHaveTextContent('v2, fall back to v1 (for all hats)')
    const form = screen.getByRole('region', { name: 'Claude in Personal' })
    expect(within(within(form).getByText('Protocol (ACP)').closest('.ag-row') as HTMLElement).getByText('Set here')).toBeVisible()
    const tabs = screen.getByRole('navigation', { name: 'Where these settings apply' })
    expect(within(tabs).getByRole('link', { name: 'Personal 1 own value' })).toBeVisible()
    const result = screen.getByRole('table', { name: 'Result per host' })
    expect(within(within(result).getByRole('rowheader', { name: 'laptop' }).closest('tr') as HTMLElement).getAllByRole('cell').map(c => c.textContent)).toContain('v1')
  })
  it('shows an offline host without values, with when it was last seen', async () => {
    open('/settings/agents/claude', {}, [host({ connected: false, last_seen_at: new Date(Date.now() - 3 * 86400_000).toISOString() })])
    const table = await screen.findByRole('table', { name: 'What each host uses' })
    const laptop = (await within(table).findByRole('rowheader', { name: 'laptop' })).closest('tr') as HTMLElement
    expect(within(laptop).getAllByRole('cell').map(c => c.textContent)).toEqual(['Offline, 3 days ago'])
  })
  it('marks what a hat sets here, warns about a mode that does not ask, and saves with the saved revision', async () => {
    const server = open('/settings/agents/claude?hat=hat-a', { 'PUT /api/hats/hat-a/session-defaults?agent=claude': json(200, record({ revision: 8, config: { model: 'sonnet', mode: 'bypass', axes: { fast: false } } })) })
    expect(await screen.findByRole('region', { name: 'Claude in Personal' })).toBeVisible()
    expect(screen.getByText('You are setting what is different in Personal. Whatever is set further right wins.')).toBeVisible()
    await waitFor(() => expect(row('Model')).toHaveValue('sonnet'))
    const model = row('Model').closest('.ui-row') as HTMLElement
    expect(within(model).getByText('Set here')).toBeVisible()
    expect(within(model).getByText(/Without this: opus, from the host\./)).toBeVisible()
    expect(within(row('Model')).getAllByRole('option').map(o => o.textContent)).toEqual(['opus (from the host)', 'opus', 'sonnet'])
    expect(row('Fast mode')).toHaveValue('false')
    expect(within(row('Fast mode')).getAllByRole('option').map(o => o.textContent)).toEqual(['Off (from the host)', 'On', 'Off'])
    expect(row('Permission mode')).toHaveValue('')
    expect(screen.queryByText('New Claude sessions in Personal act without asking you first.')).toBeNull()
    await userEvent.selectOptions(row('Permission mode'), 'bypass')
    expect(screen.getByText('New Claude sessions in Personal act without asking you first.')).toBeVisible()
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(server.sent.find(s => s.method === 'PUT')?.body).toEqual({ revision: 7, config: { model: 'sonnet', mode: 'bypass', axes: { fast: false } } }))
    expect(await screen.findByRole('status')).toHaveTextContent('Saved. New Claude sessions in Personal get it.')
    const result = screen.getByRole('table', { name: 'Result per host' })
    // Another model than the host's: the agent decides the probed axes again after the switch.
    expect(within(within(result).getByRole('rowheader', { name: 'laptop' }).closest('tr') as HTMLElement).getAllByRole('cell').map(c => c.textContent)).toEqual(['sonnet', 'bypass', '—', 'Off', '—', 'v1', 'Agent default'])
  })
  it('keeps the edits on a revision conflict; a reload shows the values saved elsewhere and saves with their revision', async () => {
    const server = open('/settings/agents/claude?hat=hat-a', {
      'GET /api/hats/hat-a/session-defaults?agent=claude': [json(200, record()), json(200, record({ revision: 9, config: { model: 'haiku', axes: { fast: true } } }))],
      'PUT /api/hats/hat-a/session-defaults?agent=claude': [json(409, { code: 'defaults_changed', message: 'Reload required' }), json(200, record({ revision: 10, config: { model: 'opus', axes: { fast: true } } }))],
    })
    await waitFor(() => expect(row('Model')).toHaveValue('sonnet'))
    await userEvent.selectOptions(row('Model'), 'opus')
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('These values changed elsewhere. Your edits are kept.')
    expect(row('Model')).toHaveValue('opus')
    expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled()
    const reads = server.sent.filter(s => s.path === '/api/hats/hat-a/session-defaults?agent=claude' && s.method === 'GET').length
    await userEvent.click(screen.getByRole('button', { name: 'Reload and review' }))
    await waitFor(() => expect(server.sent.filter(s => s.path === '/api/hats/hat-a/session-defaults?agent=claude' && s.method === 'GET').length).toBeGreaterThan(reads))
    // The edit stays; the setting not touched here shows what was saved elsewhere.
    await waitFor(() => expect(row('Fast mode')).toHaveValue('true'))
    expect(row('Model')).toHaveValue('opus')
    expect(screen.queryByRole('alert')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(server.sent.filter(s => s.method === 'PUT').at(-1)?.body).toEqual({ revision: 9, config: { model: 'opus', axes: { fast: true } } }))
  })
  it('clears the own values of a hat whose host is offline, and saves the empty record with its revision', async () => {
    const server = open('/settings/agents/claude?hat=hat-a', {
      'GET /api/hats/hat-a/session-defaults?agent=claude': json(200, record({ revision: 1, config: { model: 'unavailable' } })),
      'PUT /api/hats/hat-a/session-defaults?agent=claude': json(200, record({ revision: 2, config: {} })),
    }, [host({ connected: false })])
    await waitFor(() => expect(row('Model')).toHaveValue('unavailable'))
    expect(within(row('Model')).getAllByRole('option').map(o => o.textContent)).toEqual(['Same as the host', 'unavailable (not offered)'])
    await userEvent.click(screen.getByRole('button', { name: 'Clear own values' }))
    expect(row('Model')).toHaveValue('')
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(server.sent.find(s => s.method === 'PUT')?.body).toEqual({ revision: 1, config: {} }))
    expect(screen.getByRole('table', { name: 'Result per host' })).toHaveTextContent('No host is online to read.')
  })
  it('says where a saved value is no longer offered, and what a session there gets instead', async () => {
    open('/settings/agents/claude?hat=hat-a', { 'GET /api/hats/hat-a/session-defaults?agent=claude': json(200, record({ config: { model: 'retired', mode: 'retired' } })) })
    await waitFor(() => expect(row('Model')).toHaveValue('retired'))
    const notes = [...document.querySelectorAll('.ag-bad')].map(n => n.textContent)
    expect(notes).toEqual(['Not offered on laptop any more. New sessions there use the host’s model. Pick another one.', 'Not offered on laptop any more. Sessions there must confirm it before the first prompt. Pick another one.'])
    const result = screen.getByRole('table', { name: 'Result per host' })
    const cells = within(within(result).getByRole('rowheader', { name: 'laptop' }).closest('tr') as HTMLElement).getAllByRole('cell')
    expect(cells[0]).toHaveTextContent('Host’s modelSaved value missing')
    expect(cells[1]).toHaveTextContent('retiredMust be confirmed')
  })
  it('saves a protocol preference and the MCP servers choice', async () => {
    const server = open('/settings/agents/claude?hat=hat-a', {
      'GET /api/hats/hat-a/session-defaults?agent=claude': json(200, record({ revision: 1, config: {} })),
      'PUT /api/hats/hat-a/session-defaults?agent=claude': json(200, record({ revision: 2, config: { protocol: 'v2-v1' } })),
      'PATCH /api/hats/hat-a': json(200, hat({ ...PERSONAL, mcp_source_overrides: { claude: { policy: 'managed_only', revision: 1 } } })),
    })
    await waitFor(() => expect(row('Protocol (ACP)')).toHaveValue(''))
    expect(within(row('Protocol (ACP)')).getAllByRole('option').map(o => o.textContent)).toEqual(['v1 (the default)', 'v1', 'v2, fall back to v1', 'v2 only'])
    await userEvent.selectOptions(row('Protocol (ACP)'), 'v2-v1')
    expect(within(row('MCP servers')).getAllByRole('option').map(o => o.textContent)).toEqual(['Agent default (from the hat)', 'Only from Hennery', 'Also from the host', 'Agent default'])
    await userEvent.selectOptions(row('MCP servers'), 'managed_only')
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(server.sent.find(s => s.method === 'PATCH')?.body).toEqual({ mcp_source_overrides: { claude: 'managed_only' } }))
    expect(server.sent.find(s => s.method === 'PUT')?.body).toEqual({ revision: 1, config: { protocol: 'v2-v1' } })
    expect(within(row('MCP servers').closest('.ui-row') as HTMLElement).getByText('Set here')).toBeVisible()
    expect(screen.getByRole('navigation', { name: 'Where these settings apply' })).toHaveTextContent('Personal 2')
  })
  it('reads every online host again on request, and says so meanwhile', async () => {
    let finish!: (response: Response) => void
    const pending = new Promise<Response>(resolve => { finish = resolve })
    const server = open('/settings/agents/claude', { ['POST /api/hosts/host-1/runtime-catalog?agent=claude&cwd=%2Fhome%2Fu']: () => pending })
    const button = await screen.findByRole('button', { name: 'Read hosts again' })
    await waitFor(() => expect(button).toBeEnabled())
    fireEvent.click(button)
    expect(screen.getByRole('button', { name: 'Reading…' })).toBeDisabled()
    finish(json(200, { ...catalog, config_options: [select('model', ['haiku'])], defaults: { model: 'haiku' } }))
    await waitFor(() => expect(screen.getByRole('button', { name: 'Read hosts again' })).toBeEnabled())
    expect(server.sent.filter(s => s.method === 'POST' && s.path.includes('runtime-catalog'))).toHaveLength(1)
    const laptop = within(screen.getByRole('table', { name: 'What each host uses' })).getByRole('rowheader', { name: 'laptop' }).closest('tr') as HTMLElement
    expect(within(laptop).getAllByRole('cell')[0]).toHaveTextContent('haiku')
  })
  it('reads a host live when nothing is saved for its home folder yet', async () => {
    const server = open('/settings/agents/claude', { [CATALOG]: json(200, { ...catalog, freshness: 'unknown', config_options: [], defaults: {} }), ['POST /api/hosts/host-1/runtime-catalog?agent=claude&cwd=%2Fhome%2Fu']: json(200, catalog) })
    const table = await screen.findByRole('table', { name: 'What each host uses' })
    const laptop = (await within(table).findByRole('rowheader', { name: 'laptop' })).closest('tr') as HTMLElement
    await waitFor(() => expect(within(laptop).getAllByRole('cell')[0]).toHaveTextContent('opus'))
    expect(server.sent.filter(s => s.method === 'POST' && s.path.includes('runtime-catalog'))).toHaveLength(1)
  })
  it('compares every value side by side: bold where a column sets it, grey where it comes from further left', async () => {
    open('/settings/agents/claude?tab=compare', { [`GET ${ALL}`]: json(200, allRecord({ revision: 2, config: { mode: 'plan' } })) })
    const table = await screen.findByRole('table', { name: 'All settings, all hats' })
    await waitFor(() => expect(within(table).getAllByRole('columnheader').map(c => c.textContent)).toEqual(['Setting', 'laptop', 'All hats', 'Personal', 'Work']))
    const model = within(table).getByRole('rowheader', { name: 'Model' }).closest('tr') as HTMLElement
    const cells = within(model).getAllByRole('cell')
    expect(cells.map(c => c.textContent)).toEqual(['opus', 'opus', 'sonnet', 'opus'])
    expect(cells[1].querySelector('strong')).toBeNull(); expect(cells[2].querySelector('strong')).not.toBeNull(); expect(cells[3].querySelector('strong')).toBeNull()
    const mode = within(within(table).getByRole('rowheader', { name: 'Permission mode' }).closest('tr') as HTMLElement).getAllByRole('cell')
    expect(mode.map(c => c.textContent)).toEqual(['default', 'plan', 'plan', 'plan'])
    expect(mode[1].querySelector('strong')).not.toBeNull(); expect(mode[2].querySelector('strong')).toBeNull()
    expect(within(within(table).getByRole('rowheader', { name: 'MCP servers' }).closest('tr') as HTMLElement).getAllByRole('cell').map(c => c.textContent)).toEqual(['Per hat', '—', 'Agent default', 'Agent default'])
    expect(within(table).getByRole('link', { name: 'Personal' })).toHaveAttribute('href', '/settings/agents/claude?hat=hat-a')
    expect(screen.queryByRole('list')).toBeNull()
  })
  it('offers the tabs as one select on a phone, and keeps the way back to a new session', async () => {
    media(false)
    open('/settings/agents/claude?hat=hat-a&return=new')
    const pick = await screen.findByRole('combobox', { name: 'Settings for' })
    await waitFor(() => expect(pick).toHaveValue('hat-a'))
    expect(screen.queryByRole('navigation', { name: 'Where these settings apply' })).toBeNull()
    expect(screen.getByRole('link', { name: 'Back to new session' })).toHaveAttribute('href', '/new?restore=1')
    await userEvent.selectOptions(pick, 'compare')
    expect(location.search).toBe('?tab=compare')
  })
  it('names a hat’s page without its backend capability as not part of this deployment', async () => {
    openSettings('/settings/agents/codex', {}, [])
    expect(await screen.findByText('Agent settings are not part of this deployment.')).toBeVisible()
  })
})

it('pins the record it opened with: a later one does not rebase the write', async () => {
  const server = stubServer({ 'PUT /api/hats/hat-a/session-defaults?agent=claude': json(409, { code: 'defaults_changed', message: 'Defaults changed' }) })
  const client = new Client({ fetch: server.fetch, navigate: vi.fn(), here: () => ({ pathname: '/settings/agents/claude', search: '' }), stepUp: vi.fn() })
  const view = (revision: number) => <ClientContext.Provider value={client}><AgentHat agent="claude" hat={PERSONAL} readings={[{ host: host(), catalog }]} record={record({ revision, config: {} })} shared={null} onSaved={vi.fn()} onHatSaved={vi.fn()} onReload={vi.fn()} /></ClientContext.Provider>
  const { rerender } = render(view(1))
  await userEvent.selectOptions(row('Permission mode'), 'bypass')
  rerender(view(2))
  await userEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(server.sent).toHaveLength(1))
  expect(server.sent[0].body).toEqual({ revision: 1, config: { mode: 'bypass' } })
  expect(await screen.findByRole('alert')).toHaveTextContent('Your edits are kept')
})
