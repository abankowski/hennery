// Opt-in screenshots of the redesigned Work screen (redesign 2026-12 §7),
// for comparison with the design boards. Deterministic API fixtures; the
// real embedded bundle. Runs only with HENNERY_REDESIGN5_CAPTURES=<dir>.
import { expect, test, type BrowserContext, type Page } from '@playwright/test'
import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'

const captures = process.env.HENNERY_REDESIGN5_CAPTURES
const NOW = Date.parse('2026-10-20T14:32:00Z')
const at = (minutesAgo: number) => Math.floor(NOW / 1000) - minutesAgo * 60
const ts = '2026-10-20T14:10:00Z'
type Screen = 'work' | 'running' | 'done' | 'empty' | 'new' | 'rules' | 'rule-new' | 'all' | 'phone-list'
const SCREENS: Screen[] = ['work', 'running', 'done', 'empty', 'new', 'rules', 'rule-new', 'all', 'phone-list']

const ticket = (id: string, hat: string, fields: object) => ({
  id, hat_id: hat, project: 'platform', version: 4, reviewed_version: 4, title: '', provisional_title: false, description: '', original_request: '', authority: '',
  require_operator_access: false, criteria: [], steps: [], labels: [], milestone: null, parent_id: null, dependencies: [], source: null as { url: string; provider: string; external_id?: string } | null, priority: 2, status: 'queued',
  archived: false, next_action: '', result: '', created_at: at(60 * 24 * 3), updated_at: at(50), ...fields,
})
const billing = (status: string) => ticket('AAAA0001', 'acme', {
  title: 'Migrate the billing webhook to the new queue', status, priority: 0, milestone: 'Q1 cutover', labels: ['backend', 'billing'], updated_at: status === 'done' ? at(5) : at(50),
  source: { url: 'https://acme.atlassian.net/browse/BILL-231', provider: 'feed', external_id: 'BILL-231' }, linked_sources: 1,
  description: 'Move the webhook consumer off the legacy worker and onto the shared queue, without losing events during the switch.',
  original_request: 'Migrate the billing webhook to the new queue. Keep the shadow run until the numbers match.',
  authority: 'Push to the feature branch, open and update the pull request, run the shadow comparison. Ask before switching production traffic.',
  next_action: status === 'blocked' ? 'The staging queue rejects payloads over 256 KB. Split the event or raise the limit?' : '',
  result: status === 'done' ? 'Shadow run report: 41,200 events compared, none lost. https://github.com/acme/platform/pull/861' : '',
  steps: [{ text: 'Add the consumer', done: true }, { text: 'Run it in shadow mode', done: true }, { text: 'Switch over', done: status === 'done' }],
  criteria: [
    { text: 'No lost events in a 24 h shadow run', evidence: '41,200 events compared' },
    { text: 'p95 under 300 ms', evidence: '212 ms in dashboard run 14' },
    { text: 'Old worker removed', evidence: status === 'done' ? 'Commit 9c1e2f7' : null },
  ],
})
const acme = [
  ticket('AAAA0002', 'acme', { title: 'Settlements domain placement', status: 'working', labels: ['review'], version: 6, reviewed_version: 5, updated_at: at(12),
    source: { url: 'https://github.com/acme/platform/pull/854', provider: 'github', external_id: '854' },
    description: 'Move settlement types into their own domain package, as agreed in the architecture review.',
    steps: [{ text: 'Address review comments', done: true }, { text: 'Move the types and their tests', done: false }, { text: 'Leave an alias for the old public name', done: false }],
    criteria: [{ text: 'All review threads resolved', evidence: null }, { text: 'CI green on the pull request', evidence: null }] }),
  ticket('AAAA0003', 'acme', { title: 'Rotate the signing keys', status: 'blocked', project: 'infra', next_action: 'Which day can the old key stop working?', updated_at: at(120) }),
  ticket('AAAA0004', 'acme', { title: 'Upgrade Node to 24 across services', status: 'waiting', updated_at: at(180), source: { url: 'https://github.com/acme/platform/issues/790', provider: 'github', external_id: '790' } }),
  ticket('AAAA0005', 'acme', { title: 'Write the runbook for failed payouts', status: 'queued', priority: 1, labels: ['docs'], updated_at: at(60 * 5), source: { url: 'https://status.example.com/incidents/2026-10-20', provider: 'feed', external_id: '2026-10-20' } }),
  ticket('AAAA0006', 'acme', { title: 'Clean up unused feature flags', status: 'queued', project: 'web', updated_at: at(60 * 26), description: 'Remove flags that have been on for everyone for more than 60 days, with their dead branches.', criteria: [{ text: 'No unused flag is left in web', evidence: null }, { text: 'Tests pass', evidence: null }] }),
  ticket('AAAA0007', 'acme', { title: 'Retire the legacy export', status: 'done', archived: true, updated_at: at(60 * 24 * 9), result: 'Removed in #812.' }),
]
const robot = [ticket('BBBB0001', 'robot', { title: 'Calibrate the left gripper', status: 'blocked', project: 'motion', next_action: 'The force sensor drifts by 4%. Recalibrate now or after the firmware update?', updated_at: at(30) })]

async function fixtures(context: BrowserContext, screen: Screen, origin: string) {
  const held: (() => Promise<void>)[] = []
  const first = billing(screen === 'done' ? 'done' : 'blocked')
  const tickets = screen === 'empty' ? [] : [first, ...acme]
  const running = acme[0]
  await context.route('**/api/**', async route => {
    const url = new URL(route.request().url()), path = url.pathname, method = route.request().method()
    const json = (body: unknown, status = 200) => route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) })
    if (path.startsWith('/api/stream/')) { held.push(() => route.abort().catch(() => {})); return }
    if (path === '/api/capabilities') return json({ mode: 'full', features: ['sessions', 'hats', 'hosts', 'mcp_connections', 'session_defaults', 'native_work'] })
    if (path === '/api/hats') return json([
      { id: 'acme', name: 'Acme', colour: '#3b6fd4', created_at: ts, default_for_new_hosts: true },
      { id: 'private', name: 'Private', colour: '#2b9a7a', created_at: ts, default_for_new_hosts: false },
      { id: 'robot', name: 'Robot', colour: '#b5542a', created_at: ts, default_for_new_hosts: false },
    ])
    if (path === '/api/hosts') return json([{ host_id: 'dev', name: 'dev-box', platform: 'linux', host_version: '0.17.0', capabilities: ['images', 'files', 'park', 'steering'], default_hat_id: 'acme', workspace_roots: ['/home/dev'], connected: true }])
    if (path === '/api/view/sessions') return json({ sessions: [], epoch: 'fixture', revision: 1, waiting: 0, counts: { all: 0, waiting: 0, running: 0, hats: {} } })
    if (path === '/api/settings') return json({ public_url: origin })
    const hat = /^\/api\/hats\/([^/]+)\//.exec(path)?.[1]
    if (hat) {
      const own = hat === 'acme' ? tickets : hat === 'robot' ? robot : []
      const rest = path.slice(('/api/hats/' + hat).length)
      if (rest === '/tickets' && method === 'GET') return json({ tickets: own, next_cursor: null })
      if (rest === '/work-rules') return json({ rules: hat !== 'acme' ? [] : [
        { id: 'r1', version: 2, project: 'platform', name: 'My open pull requests', provider: 'github', source: 'acme/platform', repositories: ['acme/platform'], observer_host_id: 'dev', author: 'dev-artur', finish: 'The pull request is merged or closed', authority: 'Answer review comments, push fixes', include_existing: true, enabled: true, last_checked_at: at(5), issue: null, has_token: false },
        { id: 'r2', version: 1, project: 'platform', name: 'Incidents feed', provider: 'feed', source: 'https://status.example.com/feed.xml', author: '', finish: 'The incident is resolved', authority: 'Write the runbook', include_existing: false, enabled: true, last_checked_at: at(60 * 5), coverage_gap_since: at(60 * 5 + 22), issue: 'No answer from the feed', has_token: false },
        { id: 'r3', version: 1, project: 'platform', name: 'Dependency updates', provider: 'github', source: 'acme/platform', repositories: ['acme/platform'], observer_host_id: 'dev', author: 'update-bot', finish: 'Merged', authority: 'Merge when checks pass', include_existing: false, enabled: false, last_checked_at: null, issue: null, has_token: false },
      ] })
      if (rest === '/work/projects') return json({ projects: ['platform', 'web', 'infra'] })
      if (rest === '/work/runner') return json(hat === 'acme' ? { revision: 3, host_id: 'dev', cwd: '/home/dev/platform', agent: 'claude', concurrency: 2, enabled: true, quick_request_authority: 'Take the request to a verified result. For a pull request: answer feedback, fix CI, and merge only after the required approvals.' } : null)
      if (rest === '/ticket-categories') return json({ labels: ['backend', 'billing', 'docs', 'review'], milestones: ['Q1 cutover'] })
      if (rest === '/work-rules/preview' && method === 'POST') return json({ matches: 4, existing: 1, examples: ['acme/platform#854 Settlements domain placement', 'acme/platform#861 Billing webhook consumer', 'acme/web#120 Dark mode for the invoice page'], accessible_repositories: 2, issue: null })
      const id = /^\/(?:work\/)?tickets\/([^/]+)/.exec(rest)?.[1]
      const t = [...tickets, ...robot].find(x => x.id === id)
      if (!t) return json({ code: 'ticket_not_found', message: 'no such ticket' }, 404)
      if (rest.endsWith('/sources')) return json({ sources: t.id === first.id ? [
        { url: 'https://acme.atlassian.net/browse/BILL-231', external_owner: null, observation: '' },
        { url: 'https://github.com/acme/platform/pull/861', external_owner: null, observation: 'State: ' + (first.status === 'done' ? 'MERGED' : 'OPEN') + '. Merge: CLEAN. Review: APPROVED. Checks: SUCCESS. Head: 9c1e2f7a9c1e2f7a9c1e2f7a9c1e2f7a9c1e2f7a. Unresolved review threads: 0.', last_checked_at: at(2) },
      ] : t.source ? [{ url: t.source.url, external_owner: null, observation: t.id === running.id ? 'State: OPEN. Merge: UNKNOWN. Review: CHANGES_REQUESTED. Checks: PENDING. Head: 1111111111111111111111111111111111111111. Unresolved review threads: 2.' : '' }] : [] })
      if (rest.endsWith('/execution')) return json({ enabled: true, question: null, attempts:
        t.id === first.id ? [{ generation: 3, phase: first.status === 'done' ? 'done' : 'blocked', session_id: 's1', checkpoint: 'The shadow run passed, and 3 of 41,200 events were over the limit. All three carry invoice attachments.', next_check: null, started_at: at(80) }]
        : t.id === running.id ? [{ generation: 3, phase: 'running', session_id: 's3', checkpoint: 'Fixing the contract test after the third push', next_check: null, started_at: at(12) }]
        : [] })
      if (rest.endsWith('/results')) return json({ results: first.status === 'done' ? [
        { version: 4, at: at(5), actor: 'session:worker', result: first.result, criteria: first.criteria, kind: 'external', availability: 'observed', href: 'https://github.com/acme/platform/pull/861', check: null },
        { version: 3, at: at(60 * 20), actor: 'session:worker', result: 'Shadow run report, day 1: 20,600 events compared, none lost.', criteria: [], kind: 'text', availability: 'available', href: null, check: null },
      ] : [], next_before: null })
      if (rest.endsWith('/history')) return json({ history: [], next_before: null })
      return json(t)
    }
    if (path === '/api/mcp/connections' || path === '/api/auth/sessions' || path.endsWith('/path-rules') || path === '/api/delegation/attention') return json([])
    return json({ code: 'not_found', message: 'Unavailable in capture fixture' }, 404)
  })
  return async () => { for (const release of held) await release() }
}

async function fonts(page: Page) {
  await page.evaluate(async () => {
    for (const family of ['Inter', 'Roboto']) for (const weight of [400, 500, 600]) await document.fonts.load(`${weight} 16px "${family}"`, 'Settlements')
    await document.fonts.ready
  })
}

let collector: Collector
test.beforeAll(async () => { if (captures) collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

for (const [width, theme] of [[1280, 'light'], [1280, 'dark'], [390, 'light']] as const) for (const screen of SCREENS) test(`capture ${screen} ${width} ${theme}`, async ({ browser }) => {
  test.skip(!captures, 'Set HENNERY_REDESIGN5_CAPTURES to a directory')
  test.skip(screen === 'phone-list' && width !== 390, 'the list page is the phone layout')
  const context = await browser.newContext({ viewport: { width, height: width === 390 ? 844 : 900 }, colorScheme: theme, reducedMotion: 'reduce' })
  const hat = screen === 'all' ? '' : screen === 'empty' ? 'private' : 'acme'
  await context.addInitScript((value: string) => localStorage.setItem('hennery.hat', value), hat)
  const release = await fixtures(context, screen, collector.origin)
  try {
    const page = await context.newPage()
    await page.clock.setFixedTime(new Date(NOW))
    const path = screen === 'running' ? '/work?hat=acme&ticket=AAAA0002'
      : screen === 'new' ? '/work?hat=acme&view=new&project=platform'
      : screen === 'rules' ? '/work?hat=acme&view=rules&project=platform'
      : screen === 'rule-new' ? '/work?hat=acme&view=rules&project=platform&rule=new'
      : screen === 'all' || screen === 'phone-list' || screen === 'empty' ? '/work'
      : '/work?hat=acme&ticket=AAAA0001'
    await page.goto(collector.origin + path)
    await expect(page.locator('main')).toBeVisible()
    if (screen === 'work') {
      await expect(page.getByRole('heading', { name: 'Your decision', exact: true })).toBeVisible()
      await expect(page.getByText('Ticket came from here', { exact: true })).toBeVisible()
    } else if (screen === 'running') await expect(page.getByText('Fixing the contract test after the third push', { exact: true }).first()).toBeVisible()
    else if (screen === 'done') await expect(page.getByRole('button', { name: 'Accept and archive', exact: true })).toBeVisible()
    else if (screen === 'empty') await expect(page.getByRole('heading', { name: 'No tickets in Private', exact: true })).toBeVisible()
    else if (screen === 'new') await expect(page.getByRole('dialog', { name: 'New ticket', exact: true })).toBeVisible()
    else if (screen === 'rules') await expect(page.getByText('My open pull requests', { exact: true })).toBeVisible()
    else if (screen === 'rule-new') {
      const dialog = page.getByRole('dialog', { name: 'New source', exact: true })
      await dialog.getByLabel('Name', { exact: true }).fill('My open pull requests')
      await dialog.getByLabel('Repositories', { exact: true }).fill('acme/platform\nacme/web')
      await dialog.getByLabel('Opened by', { exact: true }).fill('dev-artur')
      await dialog.getByLabel('A ticket is finished when', { exact: true }).fill('The pull request is merged or closed')
      await dialog.getByLabel('What agents may do without asking', { exact: true }).fill('Answer review comments, push fixes')
      await dialog.getByRole('button', { name: 'Check the source', exact: true }).click()
      await expect(dialog.getByRole('button', { name: 'Turn on, open 3 tickets', exact: true })).toBeVisible()
    } else if (screen === 'all') {
      await expect(page.getByText('Calibrate the left gripper', { exact: true })).toBeVisible()
      await expect(page.getByText('Migrate the billing webhook to the new queue', { exact: true })).toBeVisible()
    } else if (screen === 'phone-list') await expect(page.getByRole('region', { name: 'Needs you', exact: true })).toBeVisible()
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    await fonts(page)
    await mkdir(captures!, { recursive: true })
    await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`), fullPage: width === 390 })
  } finally { await release(); await context.close() }
})
