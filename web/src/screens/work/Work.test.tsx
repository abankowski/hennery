import { act, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, it } from 'vitest'
import App from '../../App'
import { hat, host } from '../../test-fixtures'
import { FULL, json, stubServer, type Answer } from '../../test-server'
import type { Ticket } from '../../api/work'

const ticket: Ticket = {
  id: 'ticket-1',
  hat_id: 'hat-b',
  project: 'default',
  title: 'Collect results',
  original_request: 'Collect results',
  description: '',
  authority: '',
  steps: [],
  criteria: [],
  dependencies: [],
  labels: [],
  milestone: null,
  parent_id: null,
  priority: 2,
  created_at: 1,
  updated_at: 2,
  source: null,
  result: '',
  next_action: '',
  status: 'queued',
  version: 3,
  reviewed_version: 1,
  archived: false,
}
const base = '/api/hats/hat-b'
function open(view: string, routes: Record<string, Answer | Answer[]> = {}) {
  history.replaceState(null, '', '/work?hat=hat-b&' + view)
  const server = stubServer({
    'GET /api/capabilities': json(200, { ...FULL, features: ['native_work'] }),
    'GET /api/hats': json(200, [hat()]),
    'GET /api/hosts': json(200, [host()]),
    ['GET ' + base + '/tickets?limit=100']: json(200, { tickets: [ticket], next_cursor: null }),
    ['GET ' + base + '/work-rules']: json(200, { rules: [] }),
    ['GET ' + base + '/work/projects']: json(200, { projects: [] }),
    ['GET ' + base + '/tickets/ticket-1']: json(200, ticket),
    ['GET ' + base + '/tickets/ticket-1/sources']: json(200, { sources: [] }),
    ['GET ' + base + '/work/tickets/ticket-1/execution']: json(200, { enabled: true, attempts: [], question: null }),
    ['GET ' + base + '/ticket-categories?project=default']: json(200, { labels: [], milestones: [] }),
    ['GET ' + base + '/work/runner?project=default']: json(200, null),
    ...routes,
  })
  render(<App fetchImpl={server.fetch} />)
  return server
}
afterEach(() => history.replaceState(null, '', '/'))
it('captures a title-only request and retries the same uncertain create with its original key', async () => {
  const server = open('view=new', {
    ['POST ' + base + '/tickets']: [json(503, { code: 'unavailable', message: 'Retry later' }), json(201, ticket)],
  })
  await userEvent.type(await screen.findByLabelText('Title'), ticket.title)
  const create = screen.getByRole('button', { name: 'Create ticket' })
  await userEvent.click(create)
  expect(await screen.findByRole('alert')).toHaveTextContent('Retry later')
  await userEvent.click(create)
  expect(await screen.findByRole('heading', { name: ticket.title })).toBeVisible()
  const requests = server.sent.filter((r) => r.method === 'POST' && r.path === base + '/tickets')
  expect(requests.map((r) => r.body)).toEqual([
    expect.objectContaining({ title: ticket.title, request_key: expect.any(String), criteria: [] }),
    requests[0].body,
  ])
})
it('acknowledges only filtered changes using their observed versions across pages', async () => {
  const late = { ...ticket, id: 'ticket-2', title: 'Validate report', version: 7 }
  const server = open('', {
    ['GET ' + base + '/tickets?limit=100']: json(200, { tickets: [ticket], next_cursor: ticket.id }),
    ['GET ' + base + '/tickets?limit=100&after=' + ticket.id]: json(200, { tickets: [late], next_cursor: null }),
    ['POST ' + base + '/tickets/reviewed']: json(204),
  })
  await screen.findByText(late.title)
  await userEvent.click(screen.getByRole('button', { name: /Changes/ }))
  await userEvent.type(screen.getByLabelText('Find tickets'), 'report')
  await userEvent.click(screen.getByRole('button', { name: 'Mark 1 reviewed' }))
  expect(server.sent.find((r) => r.method === 'POST' && r.path.endsWith('/reviewed'))?.body).toEqual({
    tickets: [{ id: late.id, version: late.version }],
  })
})
it('requires a new preview when a proposed enabled rule changes', async () => {
  const preview = base + '/work-rules/preview'
  const server = open('view=rules', {
    ['POST ' + preview]: json(200, { matches: 2, existing: 1, issue: null, examples: ['Report received'] }),
  })
  await userEvent.click(await screen.findByRole('button', { name: 'New rule' }))
  await userEvent.type(screen.getByLabelText('Rule name'), 'Reports')
  await userEvent.selectOptions(screen.getByLabelText('Source type'), 'feed')
  await userEvent.type(screen.getByLabelText('Feed URL'), 'https://example.org/reports')
  await userEvent.type(screen.getByLabelText('Expected finish'), 'Review report')
  await userEvent.type(screen.getByLabelText('Permitted actions'), 'Read reports')
  await userEvent.click(screen.getByLabelText('Enable discovery'))
  await userEvent.click(screen.getByRole('button', { name: 'Preview first review' }))
  await screen.findByRole('button', { name: 'Confirm and enable' })
  await userEvent.type(screen.getByLabelText('Expected finish'), ' today')
  await screen.findByRole('button', { name: 'Preview first review' })
  expect(server.sent.find((r) => r.path === preview)?.body).toMatchObject({
    source: 'https://example.org/reports',
    project: 'default',
    enabled: true,
  })
  expect(server.sent.filter((r) => r.method === 'PUT')).toHaveLength(0)
})
it('shows a pending edited rule preview and retries a failed scan without saving', async () => {
  const rule = { id: 'existing', version: 3, project: 'default', name: 'Reports', provider: 'feed',
    source: 'https://example.org/reports', author: '', finish: 'Review reports', authority: 'Read',
    enabled: true, include_existing: true, has_token: false }
  let finishScan!: (value: Response) => void
  const scan = new Promise<Response>(resolve => { finishScan = resolve })
  const server = open('view=rules', {
    ['GET ' + base + '/work-rules']: json(200, { rules: [rule] }),
    ['POST ' + base + '/work-rules/preview']: [() => scan, json(200, { matches: 1, existing: 0, examples: [], issue: null })],
  })
  await userEvent.click(await screen.findByRole('button', { name: 'Edit rule' }))
  await userEvent.type(screen.getByLabelText('Expected finish'), ' today')
  await userEvent.click(screen.getByRole('button', { name: 'Preview changes' }))
  expect(await screen.findByText('Checking the feed for matching work…')).toBeVisible()
  expect(screen.getByRole('button', { name: 'Checking source…' })).toBeDisabled()
  await act(async () => finishScan(json(200, { matches: 0, existing: 0, examples: [], issue: 'Feed unavailable' })))
  await userEvent.click(await screen.findByRole('button', { name: 'Retry preview' }))
  expect(await screen.findByRole('button', { name: 'Confirm changes' })).toBeEnabled()
  expect(server.sent.filter(r => r.method === 'PUT')).toHaveLength(0)
})
it('keeps unsaved scoped changes editable after a version conflict', async () => {
  const server = open('ticket=ticket-1', {
    ['PATCH ' + base + '/tickets/ticket-1']: json(409, { code: 'conflict', message: 'Ticket changed' }),
  })
  await userEvent.click(await screen.findByRole('button', { name: 'Edit ticket' }))
  await userEvent.type(screen.getByLabelText('Title'), ' again')
  const save = screen.getByRole('button', { name: 'Save changes' })
  expect(save).toBeDisabled()
  await userEvent.click(screen.getByLabelText(/Confirm the updated scope/))
  await userEvent.click(save)
  await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('Ticket changed'))
  expect(screen.getByLabelText('Title')).toHaveValue(ticket.title + ' again')
  const patch = server.sent.find((r) => r.method === 'PATCH')?.body
  expect(patch).toMatchObject({ expected_version: 3, scope_confirmed: true })
  expect(patch).not.toHaveProperty('project')
})
it('discards an answer drafted before the ticket question changed', async () => {
  const before = { ...ticket, status: 'blocked', next_action: 'Include the draft report?' }
  const after = { ...before, version: 4, next_action: 'Publish the final report?' }
  let current = before
  const server = open('ticket=ticket-1', { ['GET ' + base + '/tickets/ticket-1']: () => json(200, current) })
  await userEvent.type(await screen.findByLabelText('Answer'), 'Yes, include it')
  current = after
  await act(async () => {
    window.dispatchEvent(new Event('focus'))
  })
  await screen.findByText(after.next_action)
  expect(screen.queryByRole('button', { name: 'Submit answer' })).toBeNull()
  await userEvent.click(screen.getByRole('button', { name: 'Review changed question' }))
  expect(screen.getByLabelText('Answer')).toHaveValue('')
  expect(server.sent.some((r) => r.path.endsWith('/answer'))).toBe(false)
})
it('can attach a second observed source to an existing ticket without cloning it', async () => {
  const server = open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1/sources']: json(200, {
      sources: [
        { url: 'https://example.org/first', external_owner: 'Review desk', observation: 'Waiting on validation' },
      ],
    }),
    ['POST ' + base + '/work-intake']: json(200, ticket),
  })
  expect(await screen.findByText('External steward · Review desk')).toBeVisible()
  await userEvent.click(screen.getByRole('link', { name: 'Link existing work' }))
  expect(await screen.findByLabelText('Ticket', { selector: 'select' })).toHaveValue(ticket.id)
  await userEvent.type(screen.getByLabelText('Source link'), 'https://example.org/second')
  await userEvent.click(screen.getByRole('button', { name: 'Find or create ticket' }))
  await screen.findByRole('heading', { name: ticket.title })
  expect(server.sent.find((r) => r.method === 'POST' && r.path.endsWith('/work-intake'))?.body).toMatchObject({
    url: 'https://example.org/second',
    project: ticket.project,
    ticket_id: ticket.id,
  })
})
it('sends runtime permission answers to the owning session', async () => {
  const question = { ...ticket, status: 'blocked', next_action: 'Answer the pending request in the assigned session' }
  open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: json(200, question),
    ['GET ' + base + '/work/tickets/ticket-1/execution']: json(200, {
      enabled: true,
      attempts: [],
      runtime_question: { session_id: 'assigned', pending_id: 'ask', kind: 'permission' },
    }),
  })
  expect(await screen.findByRole('link', { name: 'Answer in session' })).toHaveAttribute('href', '/sessions/assigned')
  expect(screen.queryByLabelText('Answer')).toBeNull()
})
it('recovers a lost result while keeping the completed ticket closed', async () => {
  const done = { ...ticket, status: 'done', result: '/api/sessions/worker/artifacts/item/1' }
  const server = open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: json(200, done),
    ['GET ' + base + '/tickets/ticket-1/results']: json(200, {
      results: [
        {
          result: done.result,
          criteria: [],
          at: 2,
          actor: 'worker',
          version: 3,
          kind: 'artifact',
          availability: 'lost',
          href: null,
          check: null,
        },
      ],
      next_before: null,
    }),
    ['PATCH ' + base + '/tickets/ticket-1']: json(200, { ...done, version: 4, result: 'Inspection complete' }),
  })
  expect(await screen.findByText('Result lost')).toBeVisible()
  expect(screen.queryByRole('link', { name: 'Download revision' })).toBeNull()
  await userEvent.click(screen.getByRole('button', { name: 'Update result' }))
  const result = screen.getByLabelText('Recovered result or current link')
  await userEvent.clear(result)
  await userEvent.type(result, 'Inspection complete')
  await userEvent.click(screen.getByRole('button', { name: 'Save result record' }))
  await waitFor(() =>
    expect(server.sent.find((r) => r.method === 'PATCH')?.body).toMatchObject({
      result: 'Inspection complete',
      expected_version: 3,
    })
  )
  expect(server.sent.find((r) => r.method === 'PATCH')?.body).not.toHaveProperty('status')
})
it('forgets previously loaded ticket details when the hat is removed', async () => {
  let authorized = true
  open('ticket=ticket-1', {
    ['GET ' + base + '/tickets?limit=100']: () =>
      authorized
        ? json(200, { tickets: [ticket], next_cursor: null })
        : json(404, { code: 'ticket_not_found', message: 'Hat unavailable' }),
  })
  await screen.findByRole('heading', { name: ticket.title })
  authorized = false
  await act(async () => {
    window.dispatchEvent(new Event('focus'))
  })
  expect(await screen.findByRole('alert')).toHaveTextContent('Hat unavailable')
  await waitFor(() => expect(screen.queryByRole('heading', { name: ticket.title })).toBeNull())
})
it('preserves attempt history and verifies a deleted session stopped using its generation', async () => {
  const confirmPath = base + '/work/tickets/ticket-1/confirm-stop'
  const server = open('ticket=ticket-1', {
    ['GET ' + base + '/work/tickets/ticket-1/execution']: json(200, {
      enabled: true,
      attempts: [{ generation: 4, phase: 'stopping', session_id: null, checkpoint: 'Saved report', started_at: 20 }],
      stop_verification: { generation: 4, session_id: null },
    }),
    ['POST ' + confirmPath]: json(200, { ...ticket, version: 4 }),
  })
  await userEvent.click(await screen.findByText('Execution and attempts · 1'))
  expect(screen.getByText('Attempt 4 · stopping')).toBeVisible()
  expect(screen.getAllByText('Session deleted')).toHaveLength(3)
  expect(screen.queryByRole('link', { name: 'Open session' })).toBeNull()
  expect(screen.queryByRole('link', { name: 'Inspect the previous session' })).toBeNull()
  await userEvent.click(screen.getByRole('button', { name: 'Record stop verification' }))
  const confirm = screen.getByRole('button', { name: 'Confirm previous session stopped' })
  expect(confirm).toBeDisabled()
  await userEvent.type(screen.getByLabelText('Evidence that the session stopped'), 'Verified process exit on host')
  await userEvent.click(screen.getByLabelText('I verified the previous process can no longer act'))
  await userEvent.click(confirm)
  await waitFor(() =>
    expect(server.sent.find((r) => r.path === confirmPath)?.body).toEqual({
      confirmed: true,
      expected_version: ticket.version,
      generation: 4,
      evidence: 'Verified process exit on host',
      request_key: expect.any(String),
    })
  )
})
it('previews multiple repositories with the selected hat host and no token', async () => {
  const preview = base + '/work-rules/preview'
  const server = open('view=rules', {
    'GET /api/hosts': json(200, [host(), host({ host_id: 'observer', default_hat_id: 'hat-b', name: 'Observer' })]),
    ['POST ' + preview]: json(200, { matches: 1, existing: 0, issue: 'org/two is unavailable', accessible_repositories: 1, examples: [] }),
  })
  await userEvent.click(await screen.findByRole('button', { name: 'New rule' }))
  expect(screen.queryByLabelText('GitHub read token')).not.toBeInTheDocument()
  await userEvent.selectOptions(screen.getByLabelText('Observer host'), 'observer')
  expect(screen.getByLabelText('Observer host')).not.toHaveTextContent('laptop')
  await userEvent.type(screen.getByLabelText('Rule name'), 'Review')
  const repos = screen.getByLabelText('Repositories (owner/repo, one per line)')
  await userEvent.type(repos, 'Org/One{Enter}org/two,org/one')
  await userEvent.type(screen.getByLabelText('Expected finish'), 'Merged')
  await userEvent.type(screen.getByLabelText('Permitted actions'), 'Review')
  await userEvent.click(screen.getByLabelText('Enable discovery'))
  await userEvent.click(screen.getByRole('button', { name: 'Preview first review' }))
  await screen.findByRole('button', { name: 'Confirm and enable' })
  expect(screen.getByText('1 of 2 repositories checked')).toBeVisible()
  expect(screen.getByText('org/two is unavailable')).toBeVisible()
  expect(screen.getByRole('button', { name: 'Confirm and enable' })).toBeEnabled()
  const body = server.sent.find((r) => r.path === preview)?.body
  expect(body).toMatchObject({ repositories: ['org/one', 'org/two'], observer_host_id: 'observer' })
  expect(body).not.toHaveProperty('token')
  await userEvent.type(repos, ',org/three')
  expect(screen.getByRole('button', { name: 'Preview first review' })).toBeVisible()
})
it('saves a plain request with its full text and opens the ticket', async () => {
  const server = open('', { ['POST ' + base + '/tickets']: json(201, ticket) })
  await userEvent.type(await screen.findByLabelText('Quick request'), 'Check #42{Enter}Fix the failing check')
  await userEvent.click(screen.getByRole('button', { name: 'Add to Work' }))
  await waitFor(() => expect(location.search).toContain(ticket.id))
  expect(server.sent.find((r) => r.method === 'POST' && r.path.endsWith('/tickets'))?.body).toMatchObject({
    project: 'default', title: 'Check #42', provisional_title: true, authority: expect.stringContaining('merge only after current required approvals, checks and resolved conversations'), original_request: 'Check #42\nFix the failing check', request_key: expect.any(String),
  })
})
it('shows and saves the observed project authority for a quick request', async () => {
  const authority = 'Stop when the PR is ready for review.'
  const server = open('', {
    ['GET ' + base + '/work/runner?project=default']: json(200, { revision: 3, quick_request_authority: authority }),
    ['POST ' + base + '/tickets']: json(201, ticket),
  })
  expect(await screen.findByText(authority)).toBeVisible()
  await userEvent.type(screen.getByLabelText('Quick request'), '#41')
  await userEvent.click(screen.getByRole('button', { name: 'Add to Work' }))
  expect(server.sent.find((r) => r.method === 'POST' && r.path.endsWith('/tickets'))?.body)
    .toMatchObject({ authority, expected_runner_revision: 3 })
})
it('displays the prior answer before resuming the observed question with it', async () => {
  const path = base + '/work/tickets/ticket-1'
  const server = open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: json(200, { ...ticket, status: 'blocked', next_action: 'Which operation?' }),
    ['GET ' + path + '/execution']: json(200, {
      enabled: true, attempts: [], previous_answer: { version: 2, answer: 'Review only' },
    }),
    ['POST ' + path + '/answer']: json(200, { ...ticket, status: 'queued', version: 4 }),
  })
  expect(await screen.findByText('Review only')).toBeVisible()
  await userEvent.click(screen.getByRole('button', { name: 'Resume with previous answer' }))
  const body = server.sent.find((r) => r.method === 'POST' && r.path.endsWith('/answer'))?.body
  expect(body).toMatchObject({ expected_version: ticket.version, previous_answer_version: 2, request_key: expect.any(String) })
  expect(body).not.toHaveProperty('answer')
})

it('renders agent Markdown safely while preserving raw evidence when edited', async () => {
  const evidence = 'Checked **two builds**.\n\n- [Build log](https://example.com/build)\n- Path: `src/work_item.rs`\n\n<script>alert(1)</script>'
  const blocked = { ...ticket, status: 'blocked', next_action: 'Which **build** should continue?\n\n1. Stable\n2. Preview', criteria: [{ text: 'Build verified', evidence }] }
  const server = open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: json(200, blocked),
    ['PATCH ' + base + '/tickets/ticket-1']: json(200, { ...blocked, version: 4 }),
  })
  expect(await screen.findByText('build', { selector: 'strong' })).toBeVisible()
  expect(screen.getByRole('link', { name: 'Build log' })).toHaveAttribute('href', 'https://example.com/build')
  expect(document.querySelector('.work-markdown script')).toBeNull()
  expect(screen.getByText('<script>alert(1)</script>')).toBeVisible()
  await userEvent.click(screen.getByRole('button', { name: 'Edit evidence' }))
  expect(screen.getByLabelText('Evidence')).toHaveValue(evidence)
  await userEvent.click(screen.getByRole('button', { name: 'Save evidence' }))
  expect(server.sent.find(r => r.method === 'PATCH')?.body).toMatchObject({ criteria: [{ text: 'Build verified', evidence }] })
})

it('formats recorded and older results, completion evidence and attempt checkpoints', async () => {
  const done = { ...ticket, status: 'done', result: '**Current result**' }
  const record = (version: number, result: string) => ({ version, result, at: 1, actor: 'worker', kind: 'text', availability: 'available', href: null, check: null, criteria: [{ text: 'Verified', evidence: '[Evidence log](https://example.com/log)' }] })
  open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: json(200, done),
    ['GET ' + base + '/tickets/ticket-1/results']: json(200, { results: [record(3, '**Current result**'), record(2, 'Legacy line one\nLegacy line two <status>')], next_before: null }),
    ['GET ' + base + '/work/tickets/ticket-1/execution']: json(200, { enabled: true, attempts: [
      { generation: 2, checkpoint: 'Checked **build logs**', phase: 'done', started_at: 2, session_id: null },
      { generation: 1, checkpoint: 'Earlier checkpoint', phase: 'stopped', started_at: 1, session_id: 'previous-session' },
    ] }),
  })
  expect(await screen.findByText('Current result', { selector: 'strong' })).toBeVisible()
  await userEvent.click(screen.getByText('Earlier records · 1'))
  expect(screen.getByText(/^Legacy line one.*Legacy line two <status>$/)).toBeVisible()
  await userEvent.click(screen.getAllByText('Completion evidence')[0])
  expect(screen.getAllByRole('link', { name: 'Evidence log' })[0]).toHaveAttribute('href', 'https://example.com/log')
  await userEvent.click(screen.getByText('Execution and attempts · 2'))
  expect(screen.getByRole('link', { name: 'Open session' })).toHaveAttribute('href', '/sessions/previous-session')
  const earlier = screen.getByText('Earlier checkpoint')
  const recent = screen.getAllByText('build logs', { selector: 'strong' }).at(-1)!
  expect(earlier).not.toBeVisible()
  expect(recent).not.toBeVisible()
  const toggle = screen.getByLabelText('Checkpoint for attempt 1')
  await userEvent.click(toggle)
  expect(earlier).toBeVisible()
  expect(recent).not.toBeVisible()
  await userEvent.click(toggle)
  expect(earlier).not.toBeVisible()
})

it('renders an imported description and linked pull request, including stored observations', async () => {
  const sha = '0123456789abcdef0123456789abcdef01234567'
  const pull = 'https://github.com/example/widgets/pull/42'
  const issue = 'https://example.atlassian.net/browse/UX-42'
  const description = [
    '## Summary', '', 'Check [UX-42] and inspect `widget.ts`.', '',
    '- [x] Validation complete', '', '[UX-42]: ' + issue, '', '<!-- generator marker -->', '', '> [!NOTE]', '> Review the result.',
  ].join('\n')
  open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: json(200, { ...ticket, description, original_request: 'Read [the brief](' + issue + ')' }),
    ['GET ' + base + '/tickets/ticket-1/sources']: json(200, { sources: [
      { url: pull, observation: 'State: OPEN. Merge: UNKNOWN. Review: CHANGES_REQUESTED. Checks: SUCCESS. Head: ' + sha + '. Unresolved review threads: 9.' },
      { url: 'https://example.org/report', observation: 'See [logs](https://example.org/logs).' },
    ] }),
  })
  expect(await screen.findByRole('heading', { name: 'Summary' })).toBeVisible()
  expect(screen.getByRole('link', { name: 'UX-42' })).toHaveAttribute('href', issue)
  expect(screen.getByText('widget.ts').tagName).toBe('CODE')
  expect(screen.getByRole('checkbox', { checked: true })).toBeDisabled()
  expect(screen.queryByText(/^<!-- generator marker -->$/)).toBeNull()
  expect(screen.getByText('Note').tagName).toBe('STRONG')
  expect(screen.getByRole('link', { name: 'example/widgets#42' })).toHaveAttribute('href', pull)
  expect(screen.getByText('Changes requested').tagName).toBe('DD')
  expect(screen.getByText('Unresolved review threads').nextElementSibling).toHaveTextContent('9')
  expect(screen.getByRole('link', { name: sha.slice(0, 8) })).toHaveAttribute('href', 'https://github.com/example/widgets/commit/' + sha)
  expect(screen.getByRole('link', { name: 'logs' })).toHaveAttribute('href', 'https://example.org/logs')
  await userEvent.click(screen.getByText('Scope and authority'))
  expect(screen.getByRole('link', { name: 'the brief' })).toHaveAttribute('href', issue)
})

it('discovers runner-only projects and preserves the selected settings when saving', async () => {
  const runner = { revision: 5, enabled: true, concurrency: 8, host_id: 'host-1', cwd: '/scratch/project', agent: 'claude' }
  const server = open('view=rules', {
    ['GET ' + base + '/work/projects']: json(200, { projects: ['open-mercato'] }),
    ['GET ' + base + '/work/runner?project=open-mercato']: json(200, runner),
    ['PUT ' + base + '/work/runner?project=open-mercato']: json(200, { ...runner, revision: 6 }),
  })
  const project = await screen.findByRole('combobox', { name: 'Project' })
  await screen.findByRole('option', { name: 'open-mercato' })
  await userEvent.selectOptions(project, 'open-mercato')
  expect(new URLSearchParams(location.search).get('project')).toBe('open-mercato')
  await userEvent.click(await screen.findByText('Execution settings · enabled'))
  expect(await screen.findByLabelText('Concurrent attempts')).toHaveValue(8)
  expect(screen.getByLabelText('Working directory')).toHaveValue('/scratch/project')
  expect(server.sent.filter(r => r.method !== 'GET')).toHaveLength(0)
  await userEvent.click(screen.getByRole('button', { name: 'Save execution settings' }))
  expect(server.sent.find(r => r.method === 'PUT')).toMatchObject({
    path: base + '/work/runner?project=open-mercato',
    body: expect.objectContaining({ revision: 5, concurrency: 8, enabled: true, cwd: '/scratch/project' }),
  })
})

it('keeps URL project scope and supports explicit entry of a new project', async () => {
  const server = open('view=rules&project=url-project', {
    ['GET ' + base + '/work/runner?project=url-project']: json(200, null),
    ['GET ' + base + '/work/runner?project=new-project']: json(200, null),
  })
  expect(await screen.findByRole('combobox', { name: 'Project' })).toHaveValue('url-project')
  await userEvent.click(screen.getByRole('button', { name: 'Enter a new project' }))
  await userEvent.type(screen.getByLabelText('New project name'), 'new-project')
  await userEvent.click(screen.getByRole('button', { name: 'Use project' }))
  expect(await screen.findByRole('combobox', { name: 'Project' })).toHaveValue('new-project')
  expect(new URLSearchParams(location.search).get('project')).toBe('new-project')
  expect(server.sent.filter(r => r.method !== 'GET')).toHaveLength(0)
})

it('reloads project inventory for the selected hat with a default fallback', async () => {
  const other = '/api/hats/hat-other'
  open('view=rules&project=first-only', {
    'GET /api/hats': json(200, [hat(), hat({ id: 'hat-other', name: 'Other' })]),
    ['GET ' + base + '/work/projects']: json(200, { projects: ['first-only'] }),
    ['GET ' + base + '/work/runner?project=first-only']: json(200, null),
    ['GET ' + other + '/tickets?limit=100']: json(200, { tickets: [], next_cursor: null }),
    ['GET ' + other + '/work-rules']: json(200, { rules: [] }),
    ['GET ' + other + '/work/projects']: json(200, { projects: ['other-only'] }),
    ['GET ' + other + '/work/runner?project=default']: json(200, null),
    ['GET ' + other + '/ticket-categories?project=default']: json(200, { labels: [], milestones: [] }),
  })
  await screen.findByRole('option', { name: 'first-only' })
  await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Hat' }), 'hat-other')
  await userEvent.click(await screen.findByRole('link', { name: 'Project rules' }))
  expect(await screen.findByRole('combobox', { name: 'Project' })).toHaveValue('default')
  expect(await screen.findByRole('option', { name: 'other-only' })).toBeVisible()
  expect(screen.queryByRole('option', { name: 'first-only' })).toBeNull()
})
it('adds and replaces instructions for the next round and can start a paused ticket', async () => {
  const paused = { ...ticket, status: 'paused' as const, next_action: 'Hold' }
  let current: Ticket = paused
  let execution = { enabled: true, attempts: [], question: null, instructions: [] as object[] }
  const server = open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: () => json(200, current),
    ['GET ' + base + '/work/tickets/ticket-1/execution']: () => json(200, execution),
    ['POST ' + base + '/work/tickets/ticket-1/instruction']: () => {
      current = { ...paused, version: current.version + 1, status: 'queued' }
      execution = {
        ...execution,
        instructions: [{ version: current.version, at: 1, mode: 'append', text: 'Use the staging database' }],
      }
      return json(200, current)
    },
  })
  await screen.findByText('No instructions yet. The next session follows the ticket and its last checkpoint.')
  await userEvent.type(screen.getByLabelText('Instruction'), 'Use the staging database')
  await userEvent.click(screen.getByLabelText('Start the next round now'))
  await userEvent.click(screen.getByRole('button', { name: 'Add to next round' }))
  expect(await screen.findByText('Use the staging database')).toBeVisible()
  expect(screen.getByLabelText('Instruction')).toHaveValue('')
  await userEvent.type(screen.getByLabelText('Instruction'), 'Only write the report')
  await userEvent.click(screen.getByRole('button', { name: 'Replace instructions' }))
  await waitFor(() =>
    expect(server.sent.filter((r) => r.path.endsWith('/instruction')).map((r) => r.body)).toEqual([
      expect.objectContaining({
        expected_version: 3,
        mode: 'append',
        text: 'Use the staging database',
        start_now: true,
        request_key: expect.any(String),
      }),
      expect.objectContaining({ expected_version: 4, mode: 'replace', text: 'Only write the report', start_now: false }),
    ])
  )
})
it('deletes a ticket after confirmation and refuses while a session works on it', async () => {
  const working = { ...ticket, status: 'working' as const }
  let current: Ticket = working
  const server = open('ticket=ticket-1', {
    ['GET ' + base + '/tickets/ticket-1']: () => json(200, current),
    ['DELETE ' + base + '/work/tickets/ticket-1?expected_version=3']: json(200, { deleted: true, id: 'ticket-1' }),
  })
  await userEvent.click(await screen.findByRole('button', { name: 'Delete ticket' }))
  const dialog = await screen.findByRole('dialog')
  expect(dialog).toHaveTextContent('A session is still working on this ticket')
  expect(screen.getAllByRole('button', { name: 'Delete ticket' }).at(-1)).toBeDisabled()
  await userEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  current = { ...ticket, status: 'paused' }
  await act(async () => {
    window.dispatchEvent(new Event('focus'))
  })
  await screen.findByRole('button', { name: 'Resume' })
  await userEvent.click(screen.getByRole('button', { name: 'Delete ticket' }))
  expect(await screen.findByRole('dialog')).toHaveTextContent('This cannot be undone.')
  await userEvent.click(screen.getAllByRole('button', { name: 'Delete ticket' }).at(-1)!)
  await waitFor(() => expect(location.search).toBe('?hat=hat-b'))
  expect(server.sent.some((r) => r.method === 'DELETE')).toBe(true)
})
