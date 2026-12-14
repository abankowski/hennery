import { useState } from 'react'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { expect, it } from 'vitest'
import { routed, json } from '../test-stream'
import WorkspaceOptionsEditor, { type WorkspaceOptions } from './WorkspaceOptions'

it('loads an explicit project profile, resolves the base and saves the selected preparation', async () => {
  const commit = 'a'.repeat(40)
  const server = routed(call => {
    if (call.method === 'GET') return json({ files: ['AGENTS.md'], command: 'npm ci' })
    if (call.path === '/api/workspace-preview') return json({ base_commit: commit, branch: 'main' })
    return json({ saved: true })
  })
  function Form() {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'main', files: [] })
    return <WorkspaceOptionsEditor source={{ host_id: 'host', cwd: '/repo' }} value={value} onChange={setValue} />
  }
  render(<Form />, { wrapper: server.wrapper })
  await waitFor(() => expect(screen.getByLabelText('Preparation files (one relative path per line)')).toHaveValue('AGENTS.md'))
  await screen.findByText(commit)
  expect(screen.getByLabelText('Preparation command (optional)')).toHaveValue('npm ci')
  fireEvent.click(screen.getByRole('button', { name: 'Save preparation profile' }))
  await screen.findByText('Preparation profile saved for this project.')
  expect(JSON.parse(String(server.fetch.mock.calls.find(call => call[1]?.method === 'PUT')?.[1]?.body))).toEqual({ files: ['AGENTS.md'], command: 'npm ci' })
})

it('offers revision choices and retries preview errors', async () => {
  let fail = true
  const commit = 'b'.repeat(40)
  const server = routed(call => {
    if (call.method === 'GET') return json({ files: [] })
    if (fail) return new Response(JSON.stringify({ code: 'workspace_preview_failed', message: 'Host Git failed' }), { status: 409, headers: { 'Content-Type': 'application/json' } })
    return json({ base_commit: commit, branch: 'trunk' })
  })
  function Form() {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <WorkspaceOptionsEditor source={{ session_id: 'source' }} value={value} onChange={setValue} />
  }
  render(<Form />, { wrapper: server.wrapper })
  expect(screen.getByLabelText('Start from')).toHaveValue('HEAD')
  await screen.findByText('Could not resolve the selected commit: Host Git failed')
  fail = false
  fireEvent.click(screen.getByRole('button', { name: 'Retry preview' }))
  await screen.findByText(commit)
  expect(screen.queryByText('Could not resolve the selected commit: Host Git failed')).not.toBeInTheDocument()
  fireEvent.change(screen.getByLabelText('Start from'), { target: { value: 'remote-default' } })
  await waitFor(() => expect(server.fetch.mock.calls.some(call => String(call[1]?.body).includes('remote-default'))).toBe(true))
})

it('rejects malformed preview replies instead of silently leaving start blocked', async () => {
  const server = routed(call => json(call.method === 'GET' ? { files: [] } : {}))
  function Form() {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <WorkspaceOptionsEditor source={{ session_id: 'source' }} value={value} onChange={setValue} />
  }
  render(<Form />, { wrapper: server.wrapper })
  await screen.findByText('Could not resolve the selected commit: The host returned no valid commit. Update the host and retry.')
  expect(screen.getByRole('button', { name: 'Retry preview' })).toBeEnabled()
})

it('pins the same commit again after changing the source project', async () => {
  const commit = 'c'.repeat(40)
  const server = routed(call => json(call.method === 'GET' ? { files: [] } : { base_commit: commit }))
  function Form({ cwd }: { cwd: string }) {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <><output aria-label="Selected commit">{value?.base}</output><WorkspaceOptionsEditor source={{ host_id: 'host', cwd }} value={value} onChange={setValue} /></>
  }
  const view = render(<Form cwd="/first" />, { wrapper: server.wrapper })
  await waitFor(() => expect(screen.getByLabelText('Selected commit')).toHaveTextContent(commit))
  view.rerender(<Form cwd="/second" />)
  expect(screen.getByLabelText('Selected commit')).toHaveTextContent('HEAD')
  await waitFor(() => expect(screen.getByLabelText('Selected commit')).toHaveTextContent(commit))
})

it('waits for the launcher directory to resolve before requesting profiles or commit previews', async () => {
  const commit = 'd'.repeat(40)
  const server = routed(call => json(call.method === 'GET' ? { files: [] } : { base_commit: commit }))
  function Form({ cwd }: { cwd?: string }) {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <WorkspaceOptionsEditor source={{ host_id: 'host', cwd }} value={value} onChange={setValue} />
  }
  const view = render(<Form />, { wrapper: server.wrapper })
  expect(server.fetch).not.toHaveBeenCalled()
  expect(screen.queryByRole('button', { name: 'Save preparation profile' })).not.toBeInTheDocument()
  view.rerender(<Form cwd="/selected/project" />)
  await screen.findByText(commit)
  const preview = server.fetch.mock.calls.find(call => String(call[0]).includes('/api/workspace-preview'))
  expect(JSON.parse(String(preview?.[1]?.body))).toEqual({ host_id: 'host', cwd: '/selected/project', base: 'HEAD' })
})
