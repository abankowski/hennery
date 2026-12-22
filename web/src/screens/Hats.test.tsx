import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it } from 'vitest'
import App from '../App'
import { hat, host } from '../test-fixtures'
import { FULL, json, stubServer, type Answer } from '../test-server'
import { loadManageCss, shortTargets } from '../test-targets'

const STEP_UP = json(403, { code: 'step_up_required', message: 'm' })
const PERSONAL = hat({ id: 'hat-a', name: 'Personal', colour: '#4c5fd5', default_for_new_hosts: true })
const WORK = hat()

afterEach(() => history.replaceState(null, '', '/'))

export function open(path: string, routes: Record<string, Answer | Answer[]> = {}, features: string[] = []) {
  history.replaceState(null, '', path)
  const server = stubServer({
    'GET /api/capabilities': json(200, { ...FULL, features }),
    'GET /api/hats': json(200, [PERSONAL, WORK]),
    'GET /api/hosts': json(200, [host()]),
    'GET /api/mcp/connections': json(200, []),
    'GET /api/hosts/host-1/path-rules': json(200, []),
    'GET /api/hats/hat-b/session-tools': json(200, { hat_id: 'hat-b', delegation_enabled: false, revision: 1 }),
    'GET /api/hats/hat-b/peer-access': json(200, { hat_id: 'hat-b', access: 'off', revision: 0 }),
    'GET /api/hats/hat-a/session-tools': json(200, { hat_id: 'hat-a', delegation_enabled: true, revision: 1 }),
    'GET /api/hats/hat-a/peer-access': json(200, { hat_id: 'hat-a', access: 'read', revision: 0 }),
    'POST /api/auth/step-up/password': new Response(null, { status: 204 }),
    ...routes,
  })
  render(<App fetchImpl={server.fetch} />)
  return server
}

export async function stepUp() {
  const dialog = await screen.findByRole('dialog', { name: 'This needs a fresh confirmation' })
  await userEvent.type(within(dialog).getByLabelText('Your password'), 'correct horse battery')
  await userEvent.click(within(dialog).getByRole('button', { name: 'Confirm' }))
}

export const sent = (server: ReturnType<typeof stubServer>, method: string, path: string) =>
  server.sent.filter((s) => s.method === method && s.path === path)

describe('the hats in Settings', () => {
  it('opens the first hat when none is named, and lists each hat in the menu', async () => {
    open('/settings/hats')
    expect(await screen.findByRole('heading', { level: 1, name: 'Personal' })).toBeVisible()
    expect(location.pathname).toBe('/settings/hats/hat-a')
    const menu = screen.getByRole('navigation', { name: 'Settings' })
    expect(within(menu).getByRole('link', { name: 'Personal' })).toHaveAttribute('aria-current', 'page')
    expect(within(menu).getByRole('link', { name: 'Work' })).toHaveAttribute('href', '/settings/hats/hat-b')
    expect(within(menu).getByRole('button', { name: 'New hat' })).toBeVisible()
  })
  it('says so when no hat lives at the address', async () => {
    open('/settings/hats/nope')
    expect(await screen.findByText('No hat lives at this address.')).toBeVisible()
  })
  it('turns child sessions on after a step-up, with no step-up in the write itself', async () => {
    const server = open('/settings/hats/hat-b', { 'PATCH /api/hats/hat-b/session-tools': json(200, { hat_id: 'hat-b', delegation_enabled: true, revision: 2 }) })
    const toggle = await screen.findByRole('switch', { name: 'Start child sessions' })
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await stepUp()
    await waitFor(() => expect(screen.getByRole('switch', { name: 'Start child sessions' })).toBeChecked())
    expect(sent(server, 'PATCH', '/api/hats/hat-b/session-tools').map(row => row.body)).toEqual([{ delegation_enabled: true }])
    expect(screen.getByRole('status')).toHaveTextContent('Child sessions saved. Applies at the next start or resume.')
  })
  it('keeps the saved access when the collector refuses', async () => {
    open('/settings/hats/hat-b', { 'PATCH /api/hats/hat-b/peer-access': json(409, { code: 'conflict', message: 'Changed elsewhere.' }) })
    const select = await screen.findByRole('combobox', { name: 'Access to other sessions' })
    await userEvent.selectOptions(select, 'read_write')
    await stepUp()
    expect(await screen.findByRole('alert')).toHaveTextContent('Session access could not be saved. Changed elsewhere.')
    expect(select).toHaveValue('off')
  })
  it('names what each agent has set here, and links to its page', async () => {
    open('/settings/hats/hat-b', {
      'GET /api/hosts': json(200, [host({ mcp_delivery: { custom: 'isolated' } })]),
      'GET /api/hats/hat-b/session-defaults?agent=custom': json(200, { hat_id: 'hat-b', agent: 'custom', revision: 2, config: { model: 'stored-model', axes: { fast: false } } }),
      'GET /api/hats/hat-b/session-defaults?agent=claude': json(404, { code: 'not_found', message: 'none' }),
      'GET /api/hats/hat-b/session-defaults?agent=codex': json(404, { code: 'not_found', message: 'none' }),
    })
    const agents = await screen.findByRole('region', { name: 'Agents in this hat' })
    expect(await within(agents).findByText('Set here: Model: stored-model, fast: Off')).toBeVisible()
    expect(within(agents).getAllByText('Same as all hats')).toHaveLength(2)
    expect(within(agents).getByRole('link', { name: 'Open Claude' })).toHaveAttribute('href', '/settings/defaults?hat=hat-b&agent=claude')
  })
  it('saves each notification switch as it changes, and previews the result', async () => {
    const server = open('/settings/hats/hat-b', {
      'GET /api/push/policies': json(200, [{ hat_id: 'hat-b', muted: false, details: false, generic_title: false, agent_notifications: false }]),
      'PUT /api/push/policies/hat-b': json(200, { hat_id: 'hat-b', muted: false, details: true, generic_title: false, agent_notifications: false }),
    }, ['web_push'])
    const group = await screen.findByRole('region', { name: 'Notifications for Work' })
    expect(within(group).getByText('Example project needs your answer')).toBeVisible()
    await userEvent.click(within(group).getByRole('switch', { name: 'Show the question' }))
    await waitFor(() => expect(sent(server, 'PUT', '/api/push/policies/hat-b')).toHaveLength(1))
    expect(sent(server, 'PUT', '/api/push/policies/hat-b')[0].body).toEqual({ muted: false, details: true, generic_title: false, agent_notifications: false })
    expect(await within(group).findByText('Example question text')).toBeVisible()
  })
  it('creates a hat from the menu with no step-up, and opens it', async () => {
    const created = hat({ id: 'hat-c', name: 'Club', colour: '#0f7b1f' })
    const server = open('/settings/hats/hat-b', {
      'POST /api/hats': json(201, created),
      'GET /api/hats': [json(200, [PERSONAL, WORK]), json(200, [PERSONAL, WORK]), json(200, [PERSONAL, WORK, created])],
      'GET /api/hats/hat-c/session-tools': json(200, { hat_id: 'hat-c', delegation_enabled: false, revision: 1 }),
      'GET /api/hats/hat-c/peer-access': json(200, { hat_id: 'hat-c', access: 'off', revision: 0 }),
    })
    await userEvent.click(await screen.findByRole('button', { name: 'New hat' }))
    const dialog = screen.getByRole('dialog', { name: 'New hat' })
    await userEvent.type(within(dialog).getByLabelText('Name'), 'Club')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Colour 2' }))
    await userEvent.click(within(dialog).getByRole('button', { name: 'Create hat' }))
    await waitFor(() => expect(location.pathname).toBe('/settings/hats/hat-c'))
    expect(sent(server, 'POST', '/api/hats')[0].body).toEqual({ name: 'Club', colour: '#0f7b1f', mcp_source_overrides: { claude: 'managed_only' } })
    expect(screen.queryByRole('dialog', { name: 'This needs a fresh confirmation' })).toBeNull()
  })
  it('also saves a folder for the new hat, and says when that part failed', async () => {
    const created = hat({ id: 'hat-c', name: 'Club', colour: '#295eca' })
    const server = open('/settings/hats/hat-b', {
      'POST /api/hats': json(201, created),
      'PUT /api/hosts/host-1/path-rules': json(500, { code: 'host_offline', message: 'The host is offline.' }),
    })
    await userEvent.click(await screen.findByRole('button', { name: 'New hat' }))
    const dialog = screen.getByRole('dialog', { name: 'New hat' })
    await userEvent.type(within(dialog).getByLabelText('Name'), 'Club')
    await userEvent.type(within(dialog).getByLabelText('Folder'), '/home/me/club')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Create hat' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('The hat was created, but the folder was not saved.')
    expect(sent(server, 'PUT', '/api/hosts/host-1/path-rules')[0].body).toEqual({ rules: [{ prefix: '/home/me/club', hat_id: 'hat-c' }] })
    expect(within(dialog).queryByRole('button', { name: 'Create hat' })).toBeNull()
    await userEvent.click(within(dialog).getByRole('button', { name: 'Open hat' }))
    await waitFor(() => expect(location.pathname).toBe('/settings/hats/hat-c'))
  })
  it('has every button, select and colour at least 44 px tall under 768 px', async () => {
    const unload = loadManageCss(['src/manage.css', 'src/styles/settings.css'])
    try {
      open('/settings/hats/hat-b/edit')
      await screen.findByRole('form', { name: 'Look' })
      await screen.findByRole('form', { name: 'Add folder' })
      expect(shortTargets(document.querySelector('.sp')!)).toEqual([])
    } finally { unload() }
  })
})
