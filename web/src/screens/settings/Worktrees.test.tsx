import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import Worktrees from './Worktrees'
import { Client } from '../../api/client'
import { ClientContext } from '../../app-client'
import { json, stubServer, type Answer } from '../../test-server'

const BLOCKED = { id: 'ws-1', root: '/srv/wt/club-a1', branch: 'hennery/club-a1', state: 'blocked', users: 0 }
const USED = { id: 'ws-2', root: '/srv/wt/club-b2', branch: 'hennery/club-b2', state: 'ready', users: 2 }
const FAILED = { id: 'ws-3', root: '/srv/wt/club-c3', branch: 'hennery/club-c3', state: 'failed', users: 0 }

function page(routes: Record<string, Answer | Answer[]> = {}) {
  const server = stubServer({
    'GET /api/workspaces': json(200, [BLOCKED, USED, FAILED]),
    'POST /api/workspaces/ws-1/discard': json(200, {}),
    ...routes,
  })
  const client = new Client({ fetch: server.fetch, here: () => ({ pathname: '/settings/worktrees', search: '' }), navigate: vi.fn(), stepUp: vi.fn(async () => {}) })
  render(<ClientContext.Provider value={client}><Worktrees /></ClientContext.Provider>)
  return server
}

describe('the Worktrees page', () => {
  it('separates the worktree waiting for a decision from those in use', async () => {
    page()
    const waiting = await screen.findByRole('region', { name: 'Need a decision' })
    expect(within(waiting).getByText('hennery/club-a1')).toBeVisible()
    expect(within(waiting).getByText('Uncommitted files')).toBeVisible()
    const used = screen.getByRole('region', { name: 'In use' })
    expect(within(used).getByText('Used by 2 sessions')).toBeVisible()
    expect(within(used).getByText('Preparation failed')).toBeVisible()
    expect(within(used).queryByText('hennery/club-a1')).toBeNull()
  })
  it('discards after a confirmation that names the folder and the branch', async () => {
    const server = page()
    await userEvent.click(await screen.findByRole('button', { name: 'Discard and remove' }))
    const dialog = screen.getByRole('dialog', { name: 'Discard the files and remove the worktree?' })
    expect(within(dialog).getByText('/srv/wt/club-a1')).toBeVisible()
    expect(within(dialog).getByText('hennery/club-a1')).toBeVisible()
    await userEvent.click(within(dialog).getByRole('button', { name: 'Discard and remove' }))
    await waitFor(() => expect(screen.queryByRole('region', { name: 'Need a decision' })).toBeNull())
    expect(server.sent.filter(row => row.method === 'POST').map(row => row.path)).toEqual(['/api/workspaces/ws-1/discard'])
  })
  it('removes a kept worktree whose preparation failed, after the same confirmation', async () => {
    const server = page({ 'GET /api/workspaces': json(200, [FAILED, { ...USED, id: 'ws-4', state: 'preparing', users: 0 }]), 'POST /api/workspaces/ws-3/discard': json(200, {}) })
    const used = await screen.findByRole('region', { name: 'In use' })
    expect(within(used).getByText('Being prepared')).toBeVisible()
    await userEvent.click(within(used).getByRole('button', { name: 'Remove' }))
    const dialog = screen.getByRole('dialog', { name: 'Discard the files and remove the worktree?' })
    expect(within(dialog).getByText('/srv/wt/club-c3')).toBeVisible()
    await userEvent.click(within(dialog).getByRole('button', { name: 'Discard and remove' }))
    await waitFor(() => expect(within(used).queryByText('Preparation failed')).toBeNull())
    expect(server.sent.filter(row => row.method === 'POST').map(row => row.path)).toEqual(['/api/workspaces/ws-3/discard'])
  })
  it('says when there is nothing in use, and when the list cannot be read', async () => {
    page({ 'GET /api/workspaces': json(200, []) })
    expect(await screen.findByText('No worktree in use')).toBeVisible()
    expect(screen.queryByRole('region', { name: 'Need a decision' })).toBeNull()
  })
  it('shows a failed read as an alert', async () => {
    page({ 'GET /api/workspaces': json(500, { message: 'down' }) })
    expect(await screen.findByRole('alert')).toHaveTextContent('The worktrees could not be read.')
  })
})
