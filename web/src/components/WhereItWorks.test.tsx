import { useState } from 'react'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import { routed, json } from '../test-stream'
import WhereItWorks, { PrepFailed, type PreviewState, type WorkspaceOptions } from './WhereItWorks'

const commit = (letter: string) => letter.repeat(40)

it('loads the saved preparation, pins the base to a commit and shows what is copied and run', async () => {
  const server = routed(call => {
    if (call.method === 'GET') return json({ files: ['AGENTS.md'], command: 'npm ci' })
    if (call.path === '/api/workspace-preview') return json({ base_commit: commit('a'), branch: 'main', base_ref: 'main', dirty: true })
    return json({ saved: true })
  })
  function Form() {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <><output aria-label="Selected commit">{value?.base}</output><WhereItWorks source={{ host_id: 'host', cwd: '/repo/platform' }} value={value} onChange={setValue} project="platform" /></>
  }
  render(<Form />, { wrapper: server.wrapper })
  await waitFor(() => expect(screen.getByLabelText('Selected commit')).toHaveTextContent(commit('a')))
  expect(screen.getByRole('radio', { name: 'In a new worktree' })).toBeChecked()
  expect(screen.getByRole('radio', { name: 'Where the folder is now' })).toBeChecked()
  expect(screen.getByRole('img', { name: `From main at ${'a'.repeat(7)} to a new branch` })).toBeInTheDocument()
  expect(screen.getByText('Uncommitted changes stay in the folder. The agent will not see them.')).toBeVisible()
  // The saved preparation, as a line; Change opens the editor, Save writes it.
  await screen.findByText('npm ci')
  expect(screen.getByText(/^Copies/).closest('.prep')).toHaveTextContent('Copies AGENTS.md and runs npm ci first')
  fireEvent.click(screen.getByRole('button', { name: 'Change' }))
  fireEvent.change(screen.getByLabelText('Command to run'), { target: { value: 'pnpm install' } })
  fireEvent.click(screen.getByRole('button', { name: 'Remove AGENTS.md' }))
  fireEvent.change(screen.getByLabelText('Files to copy'), { target: { value: '.env' } })
  fireEvent.click(screen.getByRole('button', { name: 'Add file' }))
  fireEvent.click(screen.getByRole('button', { name: 'Save for platform' }))
  await waitFor(() => expect(JSON.parse(String(server.fetch.mock.calls.find(call => call[1]?.method === 'PUT')?.[1]?.body))).toEqual({ files: ['.env'], command: 'pnpm install' }))
  await waitFor(() => expect(screen.getByText(/^Copies/).closest('.prep')).toHaveTextContent('Copies .env and runs pnpm install first'))
})

it('offers the bases, retries a failed resolution and names the remote default branch', async () => {
  let fail = true, previews = 0
  const server = routed(call => {
    if (call.method === 'GET') return json({ files: [] })
    if (fail) return new Response(JSON.stringify({ code: 'workspace_preview_failed', message: 'Host Git failed' }), { status: 409, headers: { 'Content-Type': 'application/json' } })
    // In order: the retry (HEAD), then Latest from origin, then where the session started.
    previews += 1
    return json(previews === 2 ? { base_commit: commit('b'), branch: 'feature', base_ref: 'trunk' } : { base_commit: commit('c'), branch: 'feature', base_ref: 'feature' })
  })
  function Form() {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <WhereItWorks source={{ session_id: 'source' }} value={value} onChange={setValue} like={{ running: true, startCommit: commit('d'), startBranch: 'main' }} />
  }
  render(<Form />, { wrapper: server.wrapper })
  expect(screen.getByRole('radio', { name: 'Where that session is now' })).toBeChecked()
  expect(screen.getByText('That session is still running')).toBeVisible()
  const alert = await screen.findByRole('alert')
  expect(alert).toHaveTextContent('Could not resolve the base: Host Git failed')
  fail = false
  fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
  await screen.findByRole('img', { name: `From feature at ${'c'.repeat(7)} to a new branch` })
  expect(screen.queryByRole('alert')).toBeNull()
  fireEvent.click(screen.getByRole('radio', { name: 'Latest from origin' }))
  await screen.findByRole('img', { name: `From trunk at ${'b'.repeat(7)} to a new branch` })
  fireEvent.click(screen.getByRole('radio', { name: 'Where that session started' }))
  await waitFor(() => expect(server.fetch.mock.calls.some(call => String(call[1]?.body).includes(commit('d')))).toBe(true))
  expect(screen.getByText('You get its last commit. Changes it has not committed stay in its folder.')).toBeVisible()
})

it('rejects a malformed preview instead of leaving start blocked in silence', async () => {
  const server = routed(call => json(call.method === 'GET' ? { files: [] } : {}))
  function Form() {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <WhereItWorks source={{ session_id: 'source' }} value={value} onChange={setValue} />
  }
  render(<Form />, { wrapper: server.wrapper })
  expect(await screen.findByRole('alert')).toHaveTextContent('The host returned no valid commit. Update the host and retry.')
  expect(screen.getByRole('button', { name: 'Retry' })).toBeEnabled()
})

it('pins the commit again after the project changes, and asks nothing before a project is chosen', async () => {
  const server = routed(call => json(call.method === 'GET' ? { files: [] } : { base_commit: commit('e'), branch: 'main' }))
  function Form({ cwd }: { cwd?: string }) {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <><output aria-label="Selected commit">{value?.base}</output><WhereItWorks source={{ host_id: 'host', cwd }} value={value} onChange={setValue} /></>
  }
  const view = render(<Form />, { wrapper: server.wrapper })
  await new Promise(resolve => setTimeout(resolve, 350))
  expect(server.fetch).not.toHaveBeenCalled()
  expect(screen.getByText('Choose a project to resolve the base.')).toBeVisible()
  view.rerender(<Form cwd="/first" />)
  await waitFor(() => expect(screen.getByLabelText('Selected commit')).toHaveTextContent(commit('e')))
  const preview = server.fetch.mock.calls.find(call => String(call[0]).includes('/api/workspace-preview'))
  expect(JSON.parse(String(preview?.[1]?.body))).toEqual({ host_id: 'host', cwd: '/first', base: 'HEAD' })
  view.rerender(<Form cwd="/second" />)
  await waitFor(() => expect(screen.getByLabelText('Selected commit')).toHaveTextContent('HEAD'))
  await waitFor(() => expect(screen.getByLabelText('Selected commit')).toHaveTextContent(commit('e')))
})

it('tells the folder card its branch and who works there, without a worktree', async () => {
  const server = routed(call => json(call.method === 'GET' ? { files: [] } : { base_commit: commit('f'), branch: 'settlements', dirty: false }))
  render(<WhereItWorks source={{ host_id: 'host', cwd: '/repo' }} value={null} onChange={() => {}} others={1} />, { wrapper: server.wrapper })
  expect(screen.getByRole('radio', { name: 'In the folder' })).toBeChecked()
  expect(screen.getByText('1 session is working here')).toBeVisible()
  await waitFor(() => expect(screen.getByRole('radio', { name: 'In the folder' })).toHaveAccessibleDescription('Same files as you and other sessions there. On settlements now.'))
  expect(server.fetch.mock.calls.filter(call => String(call[0]).includes('/api/workspace-profile'))).toHaveLength(0)
})

const FAILURE = { workspace_id: 'w1', root: '/r/.git/hennery-workspaces/w1', branch: 'hennery/w1', cwd: '/r/.git/hennery-workspaces/w1', command: 'npm ci', error: 'preparation command failed with exit code 1', output: 'npm ERR! missing script', exit_code: 1 }

it('says what failed in the kept worktree and offers the three ways on, asking before the worktree goes', async () => {
  const onRetry = vi.fn(), onSkip = vi.fn(), onRemove = vi.fn(async () => {})
  render(<PrepFailed failure={FAILURE} busy={false} onRetry={onRetry} onSkip={onSkip} onRemove={onRemove} />)
  const alert = screen.getByRole('alert')
  expect(alert).toHaveTextContent('The worktree is ready, but npm ci failed (exit code 1).')
  expect(alert).toHaveTextContent('The agent did not start. Your message is still here.')
  expect(alert).not.toHaveTextContent('preparation command failed')
  fireEvent.click(screen.getByRole('button', { name: 'What it said' }))
  expect(screen.getByText('npm ERR! missing script')).toBeVisible()
  fireEvent.click(screen.getByRole('button', { name: 'Run it again' }))
  fireEvent.click(screen.getByRole('button', { name: 'Start without it' }))
  fireEvent.click(screen.getByRole('button', { name: 'Remove the worktree' }))
  expect(onRemove).not.toHaveBeenCalled()
  const dialog = screen.getByRole('dialog', { name: 'Remove the worktree?' })
  expect(dialog).toHaveTextContent('Every file in /r/.git/hennery-workspaces/w1 goes')
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }))
  expect(screen.queryByRole('dialog')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Remove the worktree' }))
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Remove the worktree' }))
  await waitFor(() => expect(onRemove).toHaveBeenCalledOnce())
  expect(onRetry).toHaveBeenCalledOnce(); expect(onSkip).toHaveBeenCalledOnce()
})

it('says what stopped the preparation when it was not the command’s exit code', () => {
  render(<PrepFailed failure={{ ...FAILURE, error: 'preparation file .env is already in the worktree with other content', output: undefined, exit_code: undefined }} busy={false} onRetry={vi.fn()} onSkip={vi.fn()} onRemove={vi.fn(async () => {})} />)
  expect(screen.getByRole('alert')).toHaveTextContent('preparation file .env is already in the worktree with other content')
})

it('drops the previous project’s preparation when the project changes, applies an empty answer, and holds start until the profile is read', async () => {
  let release!: () => void
  const second = new Promise<void>(resolve => { release = resolve })
  const server = routed(async call => {
    if (call.method === 'GET') {
      if (call.path.includes('cwd=%2Ffirst')) return json({ files: ['AGENTS.md'], command: 'npm ci' })
      await second
      return json({ files: [] })
    }
    return json({ base_commit: commit('e'), branch: 'main' })
  })
  const previews: PreviewState[] = []
  function Form({ cwd }: { cwd: string }) {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <><output aria-label="Preparation">{JSON.stringify({ files: value?.files, command: value?.command })}</output><WhereItWorks source={{ host_id: 'host', cwd }} value={value} onChange={setValue} onPreview={state => previews.push(state)} /></>
  }
  const view = render(<Form cwd="/first" />, { wrapper: server.wrapper })
  await waitFor(() => expect(screen.getByLabelText('Preparation')).toHaveTextContent('"command":"npm ci"'))
  await waitFor(() => expect(previews.at(-1)?.profileRead).toBe(true))
  view.rerender(<Form cwd="/second" />)
  // At once nothing of the first project remains, and a start waits for the answer.
  await waitFor(() => expect(screen.getByLabelText('Preparation')).toHaveTextContent('{"files":[]}'))
  await waitFor(() => expect(previews.at(-1)?.profileRead).toBe(false))
  release()
  await waitFor(() => expect(previews.at(-1)?.profileRead).toBe(true))
  expect(screen.getByLabelText('Preparation')).toHaveTextContent('{"files":[]}')
  expect(screen.queryByText('npm ci')).toBeNull()
})

it('holds the preparation’s editing until the saved one is read, so a late answer overwrites nothing typed', async () => {
  let release!: () => void
  const server = routed(async call => {
    if (call.method === 'GET') { await new Promise<void>(resolve => { release = resolve }); return json({ files: ['.env'], command: 'make ready' }) }
    return json({ base_commit: commit('e'), branch: 'main' })
  })
  function Form() {
    const [value, setValue] = useState<WorkspaceOptions | null>({ base: 'HEAD', files: [] })
    return <><output aria-label="Preparation">{JSON.stringify({ files: value?.files, command: value?.command })}</output><WhereItWorks source={{ host_id: 'host', cwd: '/repo' }} value={value} onChange={setValue} /></>
  }
  render(<Form />, { wrapper: server.wrapper })
  await waitFor(() => expect(release).toBeDefined())
  expect(screen.getByText('Reading the saved preparation…', { exact: true })).toBeVisible()
  expect(screen.getByRole('button', { name: 'Get the copy ready' })).toBeDisabled()
  release()
  await waitFor(() => expect(screen.getByLabelText('Preparation')).toHaveTextContent('"command":"make ready"'))
  expect(screen.queryByText('Reading the saved preparation…')).toBeNull()
  expect(screen.getByRole('button', { name: 'Change' })).toBeEnabled()
})
