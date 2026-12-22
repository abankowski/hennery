// Opt-in screenshots of the Connections pages (redesign 2026-12 §9): Hosts
// with its pairing and revoke dialogs, MCP servers and one server, Skills
// and hooks and one skill, Connected apps. Deterministic API fixtures; the
// real embedded bundle. Runs only with HENNERY_REDESIGN6B_CAPTURES=<dir>.
import { expect, test, type BrowserContext, type Page } from '@playwright/test'
import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'

const captures = process.env.HENNERY_REDESIGN6B_CAPTURES
const NOW = Date.parse('2026-10-20T14:32:00Z')
const iso = (minutesAgo: number) => new Date(NOW - minutesAgo * 60000).toISOString()
const ts = '2026-10-03T10:00:00Z'
type Screen = 'hosts' | 'host-pair' | 'host-revoke' | 'mcp' | 'mcp-open' | 'skills' | 'skill-open' | 'apps'
const SCREENS: Screen[] = ['hosts', 'host-pair', 'host-revoke', 'mcp', 'mcp-open', 'skills', 'skill-open', 'apps']
const PATH: Record<Screen, string> = { hosts: '/settings/hosts', 'host-pair': '/settings/hosts', 'host-revoke': '/settings/hosts', mcp: '/settings/mcp', 'mcp-open': '/settings/mcp/docs', skills: '/settings/skills', 'skill-open': '/settings/skills/release-notes', apps: '/settings/apps' }

const HATS = [
  { id: 'acme', name: 'Acme', colour: '#295eca', created_at: ts, default_for_new_hosts: true, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
  { id: 'private', name: 'Private', colour: '#0f7b1f', created_at: ts, default_for_new_hosts: false, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
  { id: 'robot', name: 'Robot', colour: '#a94c00', created_at: ts, default_for_new_hosts: false, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
]
const host = (host_id: string, name: string, over: Record<string, unknown>) => ({ host_id, name, platform: 'linux-x64', host_version: '0.17.0', capabilities: ['resolve_path', 'workspaces', 'files', 'mcp_servers', 'skills'], default_hat_id: 'acme', workspace_roots: [], connected: true, created_at: ts, last_seen_at: iso(1), mcp_delivery: { claude: 'isolated', codex: 'default_hat_only' }, mcp_source_policies: {}, ...over })
const HOSTS = [
  host('dev', 'dev-box', {}),
  host('studio', 'studio', { platform: 'darwin-arm64', default_hat_id: 'private' }),
  host('robot-dev', 'robot-dev', { host_version: '0.16.2', capabilities: ['resolve_path'], default_hat_id: 'robot', connected: false, last_seen_at: iso(60 * 5) }),
  host('old-box', 'old-box', { host_version: '0.15.0', capabilities: [], connected: false, last_seen_at: iso(60 * 24 * 40), revoked_at: iso(60 * 24 * 30) }),
]
const connection = (id: string, slug: string, label: string, over: Record<string, unknown>) => ({ id, slug, label, url: `https://${slug}.example.com/mcp`, hat_id: 'acme', cred_kind: 'oauth_dcr', static_header: 'Authorization', static_prefix: 'Bearer ', tool_allowlist: null, internal_network: false, status: 'ok', status_note: null, account_label: null, status_at: iso(30), checked_at: iso(30), created_at: ts, updated_at: ts, has_credential: true, mounts: ['dev', 'studio'], oauth: { redirect_uri: 'https://hennery.example.com/api/mcp/oauth/callback', has_client_secret: false }, ...over })
const CONNECTIONS = [
  connection('docs', 'docs', 'Docs', { status: 'needs_auth', status_note: 'The refresh token was rejected by the vendor.', account_label: 'me@example.com', tool_allowlist: ['search', 'read_page'], has_credential: false }),
  connection('tracker', 'tracker', 'Tracker', { status: 'ok', account_label: 'me@example.com' }),
  connection('warehouse', 'warehouse', 'Warehouse', { hat_id: 'private', cred_kind: 'static', oauth: undefined, internal_network: true, mounts: ['studio'], status: 'not_connected' }),
]
const SKILLS = [
  { id: 'release-notes', name: 'release-notes', description: 'Writes release notes from merged pull requests.', content_hash: 'a3f9c2d8e1b74650a3f9c2d8e1b74650', host_ids: ['dev', 'studio'], created_at: 1790000000000, updated_at: 1790000100000 },
  { id: 'pr-review', name: 'pr-review', description: 'Reviews a pull request against the team rules.', content_hash: 'b4e0d3c9f2a85761b4e0d3c9f2a85761', host_ids: ['dev'], created_at: 1790000000000, updated_at: 1790000100000 },
  { id: 'photo-sort', name: 'photo-sort', description: 'Sorts new photos into albums.', content_hash: 'c5f1e4d0a3b96872c5f1e4d0a3b96872', host_ids: [], created_at: 1790000000000, updated_at: 1790000100000 },
]
const SKILL_MD = '# Release notes\n\nRead the pull requests merged since the last tag. Group them by what a user notices. Leave out refactoring.\n\n1. Find the last tag.\n2. List merged pull requests.\n3. Write one line for each change a user can see.\n'
const HOOK_SETS = [{ id: 'guard', name: 'guard', events: ['PreToolUse'], host_ids: ['dev'], content_hash: 'd6a2f5e1b4c07983', created_at: 1790000000000, updated_at: 1790000100000 }]
const GRANTS = [
  { client_id: 'claude', label: 'Claude', hat_id: null, scope: { hat_ids: [], all_hats: true, roots: [], all_hosts: true }, roots: [], read_metadata: true, existing_sessions: true, read_transcript: true, control_sessions: true, session_capacity: 32, expires_at: Math.floor(Date.parse('2027-01-02T12:00:00Z') / 1000), revoked: false },
  { client_id: 'chatgpt', label: 'ChatGPT', hat_id: 'private', scope: { hat_ids: ['private'], all_hats: false, roots: [{ host_id: 'studio', root: '/home/dev/notes' }], all_hosts: false }, roots: [{ host_id: 'studio', root: '/home/dev/notes' }], read_metadata: true, existing_sessions: false, expires_at: Math.floor((NOW + 3 * 86_400_000) / 1000), revoked: false },
  { client_id: 'old', label: 'Old test client', hat_id: 'acme', roots: [], read_metadata: false, existing_sessions: false, expires_at: Math.floor(NOW / 1000), revoked: true },
]
const session = (id: string, title: string, over: Record<string, unknown>) => ({ session_id: id, title, host_id: 'dev', hat_id: 'acme', cwd: '/home/dev/acme/platform', agent: 'claude', lifecycle: 'active', activity: 'idle', presumed_parked: false, question_waits: false, operator_attention: 0, parent_handled_questions: 0, created_at: ts, last_event_at: iso(0), ...over })
const SESSIONS = [
  session('s1', 'Upgrade Node to 24', { activity: 'running' }),
  session('s2', 'Settlements domain placement', { last_event_at: iso(60 * 3) }),
  session('s3', 'Move settlement fixtures', { host_id: 'studio', hat_id: 'private', last_event_at: iso(60 * 24 * 2) }),
  session('s4', 'Sort photos', { host_id: 'robot-dev', hat_id: 'robot', lifecycle: 'parked' }),
  session('s5', 'Label photos', { host_id: 'robot-dev', hat_id: 'robot', lifecycle: 'parked' }),
]

async function fixtures(context: BrowserContext) {
  const held: (() => Promise<void>)[] = []
  await context.route('**/api/**', async route => {
    const path = new URL(route.request().url()).pathname, method = route.request().method()
    const json = (body: unknown, status = 200) => route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) })
    if (path.startsWith('/api/stream/')) { held.push(() => route.abort().catch(() => {})); return }
    if (path === '/api/capabilities') return json({ mode: 'full', features: ['sessions', 'hats', 'hosts', 'mcp_connections', 'mcp_oauth', 'mcp_stdio', 'session_defaults', 'web_push', 'skills', 'hook_sets', 'external_clients'], collector_version: '0.17.0', source_commit: null })
    if (path === '/api/hats') return json(HATS)
    if (path === '/api/hosts') return json(HOSTS)
    if (path === '/api/hosts/pairing-codes' && method === 'POST') return json({ code: 'KQ7M-4HTC', expires_at: iso(-10) }, 201)
    if (path === '/api/usage/accounts') return json({ accounts: [], hats: [], hosts_without_quota: [], generated_at: iso(0) })
    if (path === '/api/view/sessions') return json({ sessions: SESSIONS, epoch: 'fixture', revision: 1, waiting: 0, counts: { all: 5, waiting: 0, running: 1, hats: { acme: 2, private: 1, robot: 2 } } })
    if (path === '/api/settings' && method === 'GET') return json({ public_url: 'https://hennery.example.com', contact: 'mailto:artur@example.com' })
    if (path === '/api/mcp/connections') return json(CONNECTIONS)
    if (path === '/api/mcp/oauth/redirect-uri') return json({ redirect_uri: 'https://hennery.example.com/api/mcp/oauth/callback' })
    if (path === '/api/mcp/stdio-servers') return json({ host_id: 'dev', hat_id: 'acme', servers: [{ name: 'filesystem', command: 'npx', args: ['-y', '@modelcontextprotocol/server-filesystem', '/home/dev/acme'], env: [] }, { name: 'postgres', command: 'mcp-postgres', args: [], env: [{ name: 'DATABASE_URL', has_value: true }] }] })
    if (path === '/api/skills') return json(SKILLS)
    if (path === '/api/skills/release-notes') return json({ item: SKILLS[0], skill_md: SKILL_MD })
    if (path === '/api/skills/release-notes/hosts') return json({ skill_id: 'release-notes', hosts: [{ host_id: 'dev', status: 'applied' }, { host_id: 'studio', status: 'applied' }, { host_id: 'robot-dev', status: 'offline' }] })
    if (path === '/api/hook-sets') return json(HOOK_SETS)
    if (path === '/api/external-clients') return json(GRANTS)
    if (path === '/api/delegation/attention' || path === '/api/push/subscriptions') return json([])
    return json({ code: 'not_found', message: 'Unavailable in capture fixture' }, 404)
  })
  return async () => { for (const release of held) await release() }
}

async function fonts(page: Page) {
  await page.evaluate(async () => {
    for (const family of ['Inter', 'Roboto']) for (const weight of [400, 500, 600]) await document.fonts.load(`${weight} 16px "${family}"`, 'Hosts')
    await document.fonts.ready
  })
}

let collector: Collector
test.beforeAll(async () => { if (captures) collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

for (const [width, theme] of [[1280, 'light'], [1280, 'dark'], [390, 'light']] as const) for (const screen of SCREENS) test(`capture ${screen} ${width} ${theme}`, async ({ browser }) => {
  test.skip(!captures, 'Set HENNERY_REDESIGN6B_CAPTURES to a directory')
  const context = await browser.newContext({ viewport: { width, height: width === 390 ? 844 : 900 }, colorScheme: theme, reducedMotion: 'reduce' })
  await context.addInitScript((value: string) => localStorage.setItem('hennery.hat', value), 'acme')
  const release = await fixtures(context)
  try {
    const page = await context.newPage()
    await page.clock.setFixedTime(new Date(NOW))
    await page.goto(collector.origin + PATH[screen])
    await expect(page.locator('main')).toBeVisible()
    if (screen === 'hosts' || screen === 'host-pair' || screen === 'host-revoke') {
      await expect(page.getByRole('listitem', { name: 'robot-dev', exact: true })).toContainText('Offline')
      await expect(page.getByRole('listitem', { name: 'dev-box', exact: true }).getByRole('combobox', { name: 'Default hat on dev-box', exact: true })).toHaveValue('acme')
      await expect(page.getByText(/^robot-dev has an older version\./)).toBeVisible()
    }
    if (screen === 'host-pair') {
      await page.getByRole('button', { name: 'Add host', exact: true }).click()
      await expect(page.getByRole('dialog', { name: 'Add a host', exact: true })).toContainText('hennery host join https://hennery.example.com KQ7M-4HTC')
    }
    if (screen === 'host-revoke') {
      await page.getByRole('button', { name: 'More for robot-dev: rename, revoke', exact: true }).click()
      await page.getByRole('menuitem', { name: 'Revoke', exact: true }).click()
      await expect(page.getByRole('dialog', { name: 'Revoke robot-dev?', exact: true })).toContainText('robot-dev is offline')
    }
    if (screen === 'mcp') {
      await expect(page.getByRole('listitem', { name: 'Docs', exact: true })).toContainText('May need sign-in')
      await expect(page.getByRole('region', { name: 'Local MCP servers', exact: true })).toContainText('filesystem')
    }
    if (screen === 'mcp-open') {
      const docs = page.getByRole('region', { name: 'Docs', exact: true })
      await expect(docs.getByRole('switch').or(docs.getByRole('checkbox', { name: 'dev-box', exact: true })).first()).toBeChecked()
      await expect(docs).toContainText('2 allowed: search, read_page')
      await expect(docs.getByRole('button', { name: /^(Connect|Reconnect)$/ })).toBeVisible()
    }
    if (screen === 'skills') {
      await expect(page.getByRole('listitem', { name: 'release-notes', exact: true })).toContainText('dev-box, studio')
      await expect(page.getByRole('tab', { name: 'Hooks', exact: true })).toContainText('1')
    }
    if (screen === 'skill-open') {
      const skill = page.getByRole('region', { name: 'release-notes', exact: true })
      await expect(skill.getByRole('switch', { name: 'dev-box', exact: true })).toBeChecked()
      await expect(skill.getByRole('heading', { name: 'Release notes', exact: true })).toBeVisible()
    }
    if (screen === 'apps') {
      await expect(page.getByRole('textbox', { name: 'Server address', exact: true })).toHaveValue('https://hennery.example.com/mcp/external/hennery')
      await expect(page.getByRole('listitem', { name: 'Claude', exact: true })).toContainText('High impact')
      await expect(page.getByRole('listitem', { name: 'Old test client', exact: true })).toContainText('Revoked')
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    await fonts(page)
    await mkdir(captures!, { recursive: true })
    await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`), fullPage: width === 390 })
  } finally { await release(); await context.close() }
})
