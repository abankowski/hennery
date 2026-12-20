import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import { Client } from '../api/client'
import { ClientContext } from '../app-client'
import { json, stubServer, type Answer } from '../test-server'
import WorkConfigProposals from './WorkConfigProposals'

const path = '/api/sessions/s/work-config-proposals'
const proposal = {
  id: 'r', session_id: 's', hat_id: 'hat', project: 'p', kind: 'rule', target_id: 'existing',
  config: { repositories: ['org/a', 'org/b'], enabled: true }, status: 'pending',
}
function open(routes: Record<string, Answer | Answer[]>) {
  const server = stubServer(routes)
  const stepUp = vi.fn(async () => {})
  const client = new Client({ fetch: server.fetch, here: () => ({ pathname: '/sessions/s', search: '' }), navigate: vi.fn(), stepUp })
  render(<ClientContext.Provider value={client}><WorkConfigProposals sessionId="s" hatId="hat" hatName="Team" /></ClientContext.Provider>)
  return { server, stepUp }
}

it('shows only this conversation’s pending changes and applies the immutable proposal after step-up', async () => {
  const { server, stepUp } = open({
    ['GET ' + path]: [json(200, { proposals: [proposal, { ...proposal, session_id: 'other', id: 'other', project: 'foreign' }] }), json(200, { proposals: [] })],
    ['POST ' + path + '/r/accept']: [json(403, { code: 'step_up_required' }), json(200, {})],
  })
  expect(await screen.findByText('org/b')).toBeVisible()
  expect(screen.queryByText('foreign')).toBeNull()
  expect(server.sent.every(call => call.method === 'GET')).toBe(true)
  await userEvent.click(screen.getByRole('button', { name: 'Apply Work settings' }))
  expect(await screen.findByText('Work settings applied.')).toBeVisible()
  expect(stepUp).toHaveBeenCalledOnce()
  expect(server.sent.filter(r => r.method === 'POST').map(r => [r.path, r.body])).toEqual([[path + '/r/accept', {}], [path + '/r/accept', {}]])
  expect(screen.queryByRole('button', { name: 'Apply Work settings' })).toBeNull()
})

it('preserves a stale proposal for inspection and lets the operator dismiss it', async () => {
  const { server } = open({
    ['GET ' + path]: json(200, { proposals: [proposal] }),
    ['POST ' + path + '/r/accept']: json(409, { message: 'Rule changed' }),
    ['POST ' + path + '/r/dismiss']: json(200, {}),
  })
  await userEvent.click(await screen.findByRole('button', { name: 'Apply Work settings' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Rule changed')
  await userEvent.click(screen.getByRole('button', { name: 'Dismiss proposal' }))
  await waitFor(() => expect(server.sent.some(r => r.method === 'POST' && r.path.endsWith('/dismiss'))).toBe(true))
  expect(await screen.findByText('Work settings proposal dismissed.')).toBeVisible()
})

it('submits exactly the displayed proposals from one project and operator turn together', async () => {
  const { server } = open({
    ['GET ' + path]: [json(200, { proposals: [
      { ...proposal, turn_id: 'a' }, { ...proposal, turn_id: 'a', id: 'runner', kind: 'runner', config: { agent: 'codex' } },
      { ...proposal, turn_id: 'b', id: 'older' }, { ...proposal, turn_id: 'a', project: 'another', id: 'other' },
    ] }), json(200, { proposals: [] })],
    ['POST ' + path + '/accept-batch']: json(200, { status: 'accepted', count: 2 }),
  })
  await userEvent.click(await screen.findByRole('button', { name: 'Apply these 2 changes together' }))
  expect(await screen.findByText('Work settings applied.')).toBeVisible()
  expect(server.sent.filter(r => r.method === 'POST').map(r => [r.path, r.body])).toEqual([
    [path + '/accept-batch', { project: 'p', proposal_ids: ['r', 'runner'] }],
  ])
})
