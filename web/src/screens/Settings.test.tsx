import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import Settings from './Settings'
import { Client } from '../api/client'
import { ClientContext } from '../app-client'
import { json, stubServer, type Answer } from '../test-server'

const logout = vi.hoisted(() => vi.fn(async () => {}))
vi.mock('../pwa/logout', () => ({ completeLogout: logout }))
afterEach(() => { vi.unstubAllGlobals(); logout.mockClear() })

function page(push = true, routes: Record<string, Answer | Answer[]> = {}) {
  const server = stubServer({
    'GET /api/push/subscriptions': json(200, [{ id: 'sub-1', endpoint_host: 'push.example', device_label: 'Phone', created_at: '2026-10-20T09:00:00Z', last_success_at: null, last_error: 'Gone', signed_out: false }]),
    'GET /api/auth/sessions': json(200, [
      { id: 'login', user_agent: '<script>bad</script>', current: true, created_at: 'today', last_seen_at: 'today', expires_at: '2026-11-01T00:00:00Z' },
      { id: 'other', user_agent: 'Mozilla/5.0 (Macintosh) AppleWebKit Chrome/130 Safari', current: false, created_at: 'today', last_seen_at: '2026-10-20T08:00:00Z', expires_at: '2026-11-02T00:00:00Z' },
    ]),
    'GET /api/auth/passkeys': json(200, [{ id: 'key/one', label: 'Personal key', created_at: '2026-10-20T09:00:00Z' }]),
    'DELETE /api/auth/passkeys/key%2Fone': new Response(null, { status: 204 }),
    'DELETE /api/auth/sessions/login': new Response(null, { status: 204 }),
    'DELETE /api/auth/sessions/other': new Response(null, { status: 204 }),
    'DELETE /api/push/subscriptions/sub-1': new Response(null, { status: 204 }),
    ...routes,
  })
  const confirm = vi.fn(async () => {})
  const client = new Client({ fetch: server.fetch, here: () => ({ pathname: '/settings', search: '' }), navigate: vi.fn(), stepUp: confirm })
  render(<ClientContext.Provider value={client}><Settings push={push} sessions={push} /></ClientContext.Provider>)
  return { server, confirm }
}

describe('the Account page', () => {
  it('lists passkeys, logins and push devices, with the user agent as isolated text', async () => {
    page()
    expect(await screen.findByRole('button', { name: 'Remove Personal key' })).toBeVisible()
    expect(screen.getByText('Passkey, not used yet')).toBeVisible()
    const agent = await screen.findByText('<script>bad</script>', { exact: true })
    expect(agent.tagName).toBe('BDI')
    expect(document.querySelector('script')).toBeNull()
    expect(screen.getByText('Chrome on macOS')).toBeVisible()
    expect(screen.getByText('This device')).toBeVisible()
    expect(await screen.findByRole('button', { name: 'Remove Phone' })).toBeVisible()
    expect(screen.getByText('Gone')).toBeVisible()
  })
  it('registers a passkey through the ceremony and shows the returned label', async () => {
    vi.stubGlobal('PublicKeyCredential', class {})
    const original = Object.getOwnPropertyDescriptor(navigator, 'credentials')
    const credential = { id: 'credential', type: 'public-key' }
    const create = vi.fn(async () => ({ toJSON: () => credential }))
    Object.defineProperty(navigator, 'credentials', { configurable: true, value: { create } })
    try {
      const { server } = page(true, {
        'POST /api/auth/passkeys/register/start': json(200, { ceremony_id: 'ceremony', options: { publicKey: { challenge: 'AQ', user: { id: 'Ag' } } } }),
        'POST /api/auth/passkeys/register/finish': json(200, { id: 'new-key', label: 'Returned label', created_at: '2026-10-20T12:00:00Z' }),
      })
      await userEvent.click(await screen.findByRole('button', { name: 'Add passkey' }))
      const dialog = screen.getByRole('dialog', { name: 'Add a passkey' })
      await userEvent.type(within(dialog).getByLabelText('Passkey label', { exact: true }), 'New key')
      await userEvent.click(within(dialog).getByRole('button', { name: 'Add passkey' }))
      expect(await screen.findByText('Returned label')).toBeVisible()
      expect(screen.queryByRole('dialog')).toBeNull()
      expect(create).toHaveBeenCalledTimes(1)
      expect(server.sent.find(row => row.path.endsWith('/register/start'))?.body).toEqual({ label: 'New key' })
      expect(server.sent.find(row => row.path.endsWith('/register/finish'))?.body).toEqual({ ceremony_id: 'ceremony', credential })
    } finally {
      if (original) Object.defineProperty(navigator, 'credentials', original)
      else Reflect.deleteProperty(navigator, 'credentials')
    }
  })
  it('cannot add a passkey where the browser has none', async () => {
    page()
    expect(await screen.findByRole('button', { name: 'Add passkey' })).toBeDisabled()
  })
  it('keeps a passkey when its removal is cancelled, and removes it when confirmed', async () => {
    const { server } = page()
    await userEvent.click(await screen.findByRole('button', { name: 'Remove Personal key' }))
    await userEvent.click(within(screen.getByRole('dialog', { name: 'Remove this passkey?' })).getByRole('button', { name: 'Cancel' }))
    expect(screen.getByRole('button', { name: 'Remove Personal key' })).toBeVisible()
    expect(server.sent.filter(row => row.method === 'DELETE')).toEqual([])
    await userEvent.click(screen.getByRole('button', { name: 'Remove Personal key' }))
    await userEvent.click(within(screen.getByRole('dialog', { name: 'Remove this passkey?' })).getByRole('button', { name: 'Remove passkey' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Remove Personal key' })).toBeNull())
    expect(server.sent.find(row => row.method === 'DELETE')?.path).toBe('/api/auth/passkeys/key%2Fone')
    expect(screen.getByText('No passkeys yet')).toBeVisible()
  })
  it('signs this device out after a confirmation, and another device without leaving', async () => {
    const { server } = page()
    const rows = await screen.findAllByRole('button', { name: 'Sign out' })
    await userEvent.click(rows[1])
    await userEvent.click(within(screen.getByRole('dialog', { name: 'Sign out Chrome on macOS?' })).getByRole('button', { name: 'Sign out' }))
    await waitFor(() => expect(server.sent.filter(row => row.method === 'DELETE').map(row => row.path)).toEqual(['/api/auth/sessions/other']))
    expect(logout).not.toHaveBeenCalled()
    await userEvent.click(screen.getAllByRole('button', { name: 'Sign out' })[0])
    await userEvent.click(within(screen.getByRole('dialog', { name: 'Sign out of this device?' })).getByRole('button', { name: 'Sign out' }))
    await waitFor(() => expect(logout).toHaveBeenCalledTimes(1))
    expect(server.sent.filter(row => row.method === 'DELETE').map(row => row.path)).toContain('/api/auth/sessions/login')
  })
  it('removes a push device after a confirmation', async () => {
    const { server } = page()
    await userEvent.click(await screen.findByRole('button', { name: 'Remove Phone' }))
    await userEvent.click(within(screen.getByRole('dialog', { name: 'Stop notifications on this device?' })).getByRole('button', { name: 'Remove device' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Remove Phone' })).toBeNull())
    expect(server.sent.find(row => row.method === 'DELETE')?.path).toBe('/api/push/subscriptions/sub-1')
    expect(screen.getByText('No device yet')).toBeVisible()
  })
  it('shows a refusal inside the dialog and keeps the row', async () => {
    page(true, { 'DELETE /api/auth/passkeys/key%2Fone': json(409, { code: 'last_factor', message: 'Keep one way to sign in.' }) })
    await userEvent.click(await screen.findByRole('button', { name: 'Remove Personal key' }))
    const dialog = screen.getByRole('dialog', { name: 'Remove this passkey?' })
    await userEvent.click(within(dialog).getByRole('button', { name: 'Remove passkey' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('Keep one way to sign in.')
    expect(screen.getByRole('button', { name: 'Remove Personal key' })).toBeVisible()
  })
  it('isolates a failed read from the other groups', async () => {
    page(true, { 'GET /api/auth/sessions': json(500, { message: 'Devices unavailable' }) })
    expect(await screen.findByRole('button', { name: 'Remove Personal key' })).toBeVisible()
    expect(await screen.findByText('Devices unavailable')).toBeVisible()
    expect(screen.getByRole('button', { name: 'Retry devices' })).toBeVisible()
    expect(await screen.findByRole('button', { name: 'Remove Phone' })).toBeVisible()
  })
  it('without push omits the push devices and asks for none', async () => {
    const { server } = page(false)
    await screen.findByRole('button', { name: 'Remove Personal key' })
    expect(screen.queryByRole('region', { name: 'Devices that get notifications' })).toBeNull()
    expect(server.sent.some(c => c.path.includes('/api/push'))).toBe(false)
  })
})
