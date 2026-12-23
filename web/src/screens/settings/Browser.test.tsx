import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import Browser from './Browser'
import { Client } from '../../api/client'
import { ClientContext } from '../../app-client'
import { json, stubServer, type Answer } from '../../test-server'

const OFF = { subscription: null, record: { generation: 0, enabled: false }, matches: true }
const mocked = vi.hoisted(() => ({ permission: vi.fn(), enable: vi.fn(), disable: vi.fn(), reconcile: vi.fn(), reg: {} }))
vi.mock('../../pwa/lifecycle', () => ({ usePwa: () => ({ registration: mocked.reg, error: null }), registerWorker: vi.fn() }))
vi.mock('../../pwa/device', async (original) => {
  const actual = await original<typeof import('../../pwa/device')>()
  return { ...actual, BrowserPush: class {
    enable = mocked.enable; disable = mocked.disable
    reconcile = mocked.reconcile
  } }
})
vi.mock('../../pwa/journal', () => ({ pushJournal: () => ({ read: async () => ({ generation: 0, enabled: false }) }) }))
beforeEach(() => {
  vi.stubGlobal('Notification', { permission: 'default', requestPermission: mocked.permission.mockReset().mockResolvedValue('granted') })
  vi.stubGlobal('PushManager', class {})
  vi.stubGlobal('isSecureContext', true)
  Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: {} })
  Object.defineProperty(navigator, 'locks', { configurable: true, value: { request: vi.fn() } })
  mocked.enable.mockReset(); mocked.disable.mockReset(); mocked.reconcile.mockReset().mockResolvedValue(OFF)
  localStorage.clear(); document.documentElement.removeAttribute('data-theme')
})
afterEach(() => vi.unstubAllGlobals())

function page(push = true, routes: Record<string, Answer | Answer[]> = {}) {
  const server = stubServer({
    'GET /api/push/vapid': json(200, { public_key: btoa(String.fromCharCode(4, ...Array(64).fill(1))) }),
    'GET /api/push/subscriptions': json(200, []),
    ...routes,
  })
  const confirm = vi.fn(async () => {})
  const client = new Client({ fetch: server.fetch, here: () => ({ pathname: '/settings/browser', search: '' }), navigate: vi.fn(), stepUp: confirm })
  render(<ClientContext.Provider value={client}><Browser push={push} /></ClientContext.Provider>)
  return { server, confirm }
}

describe('the This browser page', () => {
  it('sets the theme and the tool display from the segmented controls', async () => {
    page(false)
    await userEvent.click(screen.getByRole('button', { name: 'Dark' }))
    expect(screen.getByRole('button', { name: 'Dark' })).toHaveAttribute('aria-pressed', 'true')
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark')
    await userEvent.click(screen.getByRole('button', { name: 'Expanded' }))
    expect(screen.getByRole('button', { name: 'Expanded' })).toHaveAttribute('aria-pressed', 'true')
  })
  it('without push shows no notification switch and asks for nothing', async () => {
    const { server } = page(false)
    expect(screen.queryByRole('switch')).toBeNull()
    expect(server.sent).toEqual([])
  })
  it('asks the browser for permission in the tap, then confirms, then registers', async () => {
    const { confirm } = page()
    const toggle = await screen.findByRole('switch', { name: 'Notifications in this browser' })
    await waitFor(() => expect(toggle).toBeEnabled())
    expect(mocked.permission).not.toHaveBeenCalled()
    mocked.enable.mockImplementation(() => { expect(mocked.permission).toHaveBeenCalledTimes(1); return Promise.resolve() })
    await userEvent.click(toggle)
    await waitFor(() => expect(mocked.enable).toHaveBeenCalledTimes(1))
    expect(confirm).toHaveBeenCalledTimes(1)
    expect(mocked.permission.mock.invocationCallOrder[0]).toBeLessThan(confirm.mock.invocationCallOrder[0])
  })
  it('finishes turning off after a partial failure instead of turning notifications on again', async () => {
    vi.stubGlobal('Notification', { permission: 'granted', requestPermission: mocked.permission })
    mocked.reconcile.mockResolvedValue({ subscription: { endpoint: 'https://push.example/e1' }, record: { generation: 2, enabled: true, id: 'd1' }, matches: true })
    mocked.disable.mockResolvedValueOnce({ server: true, browser: false }).mockResolvedValueOnce({ server: true, browser: true })
    page(true, { 'GET /api/push/subscriptions': json(200, [{ id: 'd1', label: 'Here', user_agent: 'UA', created_at: '2026-12-01T00:00:00Z', signed_out: false }]) })
    const toggle = await screen.findByRole('switch', { name: 'Notifications in this browser' })
    await waitFor(() => expect(toggle).toBeChecked())
    await userEvent.click(toggle)
    expect(await screen.findByRole('status')).toHaveTextContent('browser cleanup is unconfirmed. Finish turning them off.')
    expect(mocked.disable).toHaveBeenCalledTimes(1)
    expect(screen.getByRole('switch', { name: 'Notifications in this browser' })).not.toBeChecked()
    await userEvent.click(screen.getByRole('button', { name: 'Finish turning off' }))
    await waitFor(() => expect(mocked.disable).toHaveBeenCalledTimes(2))
    expect(mocked.disable).toHaveBeenLastCalledWith(true)
    expect(mocked.enable).not.toHaveBeenCalled()
    expect(await screen.findByRole('status')).toHaveTextContent('Notifications are off in this browser.')
    expect(screen.queryByRole('button', { name: 'Finish turning off' })).toBeNull()
  })
  it('says when permission was refused, without registering', async () => {
    mocked.permission.mockResolvedValue('denied')
    page()
    const toggle = await screen.findByRole('switch', { name: 'Notifications in this browser' })
    await waitFor(() => expect(toggle).toBeEnabled())
    await userEvent.click(toggle)
    expect(await screen.findByRole('status')).toHaveTextContent('Notifications were not turned on.')
    expect(mocked.enable).not.toHaveBeenCalled()
  })
  it('shows a failed check as an alert, with the look still usable', async () => {
    page(true, { 'GET /api/push/vapid': json(500, { message: 'Notification service unavailable' }) })
    expect(await screen.findByRole('alert')).toHaveTextContent('Notification service unavailable')
    expect(screen.getByRole('button', { name: 'Check again' })).toBeVisible()
    expect(screen.getByRole('button', { name: 'Light' })).toBeVisible()
  })
  it('without origin locks keeps the switch off and never prompts', async () => {
    Object.defineProperty(navigator, 'locks', { configurable: true, value: undefined })
    page()
    const toggle = await screen.findByRole('switch', { name: 'Notifications in this browser' })
    expect(toggle).toBeDisabled()
    expect(mocked.permission).not.toHaveBeenCalled()
  })
})
