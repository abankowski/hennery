import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import Collector from './Collector'
import { Client } from '../../api/client'
import { ClientContext } from '../../app-client'
import { CollectorVersionContext } from '../../components/VersionInfo'
import { json, stubServer, type Answer } from '../../test-server'

function page(push = true, routes: Record<string, Answer | Answer[]> = {}) {
  const server = stubServer({
    'GET /api/settings': json(200, { public_url: 'https://app.example', contact: 'mailto:test@example.invalid' }),
    'GET /api/settings/attachments': json(200, { count: 2, bytes: 42 }),
    'GET /api/settings/host-removals': json(200, []),
    'PATCH /api/settings': json(200, { public_url: 'https://app.example', contact: 'mailto:new@example.invalid' }),
    ...routes,
  })
  const client = new Client({ fetch: server.fetch, here: () => ({ pathname: '/settings/collector', search: '' }), navigate: vi.fn(), stepUp: vi.fn(async () => {}) })
  render(<ClientContext.Provider value={client}><CollectorVersionContext.Provider value={{ collector_version: '0.17.0' } as never}><Collector push={push} sessions={push} /></CollectorVersionContext.Provider></ClientContext.Provider>)
  return server
}

describe('the Collector page', () => {
  it('shows the address, the version and the stored images', async () => {
    page()
    expect(await screen.findByText('https://app.example', { exact: true })).toBeVisible()
    expect(screen.getByText('hennery 0.17.0')).toBeVisible()
    expect(await screen.findByText('2 files, 1 kB')).toBeVisible()
    expect(await screen.findByText('Nothing to clean up')).toBeVisible()
  })
  it('sends only the contact and shows the value read back', async () => {
    const server = page()
    const contact = await screen.findByLabelText('Push contact', { exact: true })
    await userEvent.clear(contact); await userEvent.type(contact, 'mailto:new@example.invalid')
    await userEvent.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(server.sent.filter(c => c.method === 'PATCH')).toHaveLength(1))
    expect(server.sent.find(c => c.method === 'PATCH')?.body).toEqual({ contact: 'mailto:new@example.invalid' })
    expect(await screen.findByRole('status')).toHaveTextContent('Contact saved.')
  })
  it('describes cleanup from actual receipts without claiming unreported removal', async () => {
    page(true, { 'GET /api/settings/host-removals': json(200, [
      { id: 'pending', agent: 'Pending agent', state: 'pending', attempts: 0 },
      { id: 'missing', agent: 'Unknown agent', state: 'final', attempts: 1 },
      ...(['removed', 'partial', 'none', 'pending'] as const).map((state, index) => ({ id: String(index), agent: `Agent ${index}`, state: 'final', attempts: 1, last_result: { state, remaining: [], notes: [] } })),
    ]) })
    const group = await screen.findByRole('region', { name: 'Transcript cleanup on hosts' })
    for (const text of ['Pending agent: Waiting for the host to retry', 'Unknown agent: No cleanup result reported', 'Agent 0: Transcript removed', 'Agent 1: Transcript removed in part', 'Agent 2: No agent transcript record', 'Agent 3: Transcript removal unconfirmed']) {
      expect(within(group).getByText((_, element) => element?.classList.contains('ui-row-title') === true && element.textContent === text)).toBeVisible()
    }
  })
  it('without push and sessions shows the server only', async () => {
    const server = page(false)
    expect(await screen.findByText('https://app.example', { exact: true })).toBeVisible()
    expect(screen.queryByLabelText('Push contact')).toBeNull()
    expect(screen.queryByRole('region', { name: 'Transcript cleanup on hosts' })).toBeNull()
    expect(server.sent.map(c => c.path)).toEqual(['/api/settings'])
  })
})
