// Opt-in screenshots of the redesigned Settings pages (redesign 2026-12
// §9), for comparison with the design boards. Deterministic API fixtures;
// the real embedded bundle. Runs only with HENNERY_REDESIGN6_CAPTURES=<dir>.
import { expect, test, type BrowserContext, type Page } from '@playwright/test'
import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'

const captures = process.env.HENNERY_REDESIGN6_CAPTURES
const NOW = Date.parse('2026-10-20T14:32:00Z')
const iso = (minutesAgo: number) => new Date(NOW - minutesAgo * 60000).toISOString()
const ts = '2026-10-03T10:00:00Z'
type Screen = 'account' | 'browser' | 'hat' | 'hat-edit' | 'hat-folders-changed' | 'hat-delete' | 'hat-new' | 'limits' | 'worktrees' | 'collector' | 'step-up' | 'phone-list' | 'palette'
const SCREENS: Screen[] = ['account', 'browser', 'hat', 'hat-edit', 'hat-folders-changed', 'hat-delete', 'hat-new', 'limits', 'worktrees', 'collector', 'step-up', 'phone-list', 'palette']
const session = (id: string, title: string, over: Record<string, unknown>) => ({ session_id: id, title, host_id: 'dev', hat_id: 'acme', cwd: '/home/dev/acme/platform', agent: 'claude', lifecycle: 'active', activity: 'idle', presumed_parked: false, question_waits: false, operator_attention: 0, parent_handled_questions: 0, created_at: ts, last_event_at: iso(0), ...over })
const PALETTE_SESSIONS = [
  session('s1', 'Settlements domain placement', { activity: 'running', git_branch: 'settlements-domain' }),
  session('s2', 'Move settlement fixtures', { last_event_at: iso(60 * 24 * 6), git_branch: 'fixtures' }),
]

const HATS = [
  { id: 'acme', name: 'Acme', colour: '#295eca', created_at: ts, default_for_new_hosts: true, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0, mcp_source_overrides: { claude: { policy: 'managed_only', revision: 1 } } },
  { id: 'private', name: 'Private', colour: '#0f7b1f', created_at: ts, default_for_new_hosts: false, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
  { id: 'robot', name: 'Robot', colour: '#a94c00', created_at: ts, default_for_new_hosts: false, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
]
const HOSTS = [
  { host_id: 'dev', name: 'dev-box', platform: 'linux-x64', host_version: '0.17.0', capabilities: ['resolve_path'], default_hat_id: 'acme', workspace_roots: ['/home/dev'], connected: true, created_at: ts, last_seen_at: iso(1), mcp_delivery: { claude: 'isolated', codex: 'isolated' }, mcp_source_policies: { claude: ['managed_only', 'managed_plus_native'] } },
  { host_id: 'studio', name: 'studio', platform: 'darwin-arm64', host_version: '0.17.0', capabilities: ['resolve_path'], default_hat_id: 'private', workspace_roots: [], connected: true, created_at: ts, last_seen_at: iso(3), mcp_delivery: { claude: 'isolated' }, mcp_source_policies: {} },
  { host_id: 'robot-dev', name: 'robot-dev', platform: 'linux-x64', host_version: '0.16.2', capabilities: [], default_hat_id: 'robot', workspace_roots: [], connected: false, created_at: ts, last_seen_at: iso(60 * 5), mcp_delivery: {}, mcp_source_policies: {} },
]

async function fixtures(context: BrowserContext) {
  const held: (() => Promise<void>)[] = []
  await context.route('**/api/**', async route => {
    const url = new URL(route.request().url()), path = url.pathname, method = route.request().method()
    const json = (body: unknown, status = 200) => route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) })
    if (path.startsWith('/api/stream/')) { held.push(() => route.abort().catch(() => {})); return }
    if (path === '/api/capabilities') return json({ mode: 'full', features: ['sessions', 'hats', 'hosts', 'mcp_connections', 'session_defaults', 'web_push', 'skills', 'external_clients'], collector_version: '0.17.0', source_commit: null })
    if (path === '/api/hats') return json(HATS)
    if (path === '/api/hosts') return json(HOSTS)
    if (path === '/api/view/sessions') return json({ sessions: [], epoch: 'fixture', revision: 1, waiting: 0, counts: { all: 0, waiting: 0, running: 0, hats: {} } })
    if (path === '/api/settings' && method === 'GET') return json({ public_url: 'https://hennery.example.com', contact: 'mailto:artur@example.com' })
    if (path === '/api/settings/attachments') return json({ count: 212, bytes: 48 * 1048576 })
    if (path === '/api/settings/host-removals') return json([{ id: 'r1', agent: 'claude', state: 'pending', attempts: 2 }])
    if (path === '/api/settings/idle-parking') return json({ idle_timeout_secs: 1800 })
    if (path === '/api/settings/delegation-limits') return json({ children: 8, starts_per_operator_epoch: 32, automatic_wakes_per_operator_epoch: 20 })
    if (path === '/api/auth/passkeys') return json([
      { id: 'k1', label: 'MacBook Touch ID', created_at: ts, last_used_at: iso(60 * 2) },
      { id: 'k2', label: 'iPhone', created_at: ts, last_used_at: iso(60 * 24 * 3) },
    ])
    if (path === '/api/auth/sessions') return json([
      { id: 'l1', user_agent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/130.0 Safari/537.36', created_at: ts, last_seen_at: iso(0), expires_at: iso(-60 * 24 * 12), current: true },
      { id: 'l2', user_agent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Version/18.0 Mobile/15E148 Safari/604.1', created_at: ts, last_seen_at: iso(60 * 3), expires_at: iso(-60 * 24 * 20), current: false },
    ])
    if (path === '/api/push/subscriptions' && method === 'GET') return json([
      { id: 'p1', endpoint_host: 'web.push.apple.com', device_label: 'iPhone', created_at: ts, last_success_at: iso(45), last_error: null, signed_out: false },
      { id: 'p2', endpoint_host: 'fcm.googleapis.com', device_label: 'MacBook', created_at: ts, last_success_at: null, last_error: 'Gone (410)', signed_out: false },
    ])
    if (path === '/api/push/vapid') return json({ public_key: 'BMlT3OhIDT4ck3QBOUmzFdNkhRBeQ3g_uGjlGmmoDLeBQ_c4Pb9LOzYS1bTbpl_6Dw0SEJLUTAW9l80N4o1t3gY' })
    if (path === '/api/push/policies') return json([{ hat_id: 'acme', muted: false, details: false, generic_title: false, agent_notifications: true }, { hat_id: 'private', muted: true, details: false, generic_title: true, agent_notifications: false }])
    if (path === '/api/workspaces') return json([
      { id: 'w1', root: '/home/dev/.hennery/worktrees/platform-a1b2', branch: 'hennery/billing-webhook', state: 'blocked', users: 0 },
      { id: 'w2', root: '/home/dev/.hennery/worktrees/platform-c3d4', branch: 'hennery/settlements', state: 'ready', users: 2 },
      { id: 'w3', root: '/home/dev/.hennery/worktrees/web-e5f6', branch: 'hennery/dark-mode', state: 'ready', users: 1 },
    ])
    if (path === '/api/external-clients') return json([{ id: 'c1', revoked: false }])
    if (path === '/api/hats/acme/session-tools') return json({ hat_id: 'acme', delegation_enabled: true, revision: 2 })
    if (path === '/api/hats/acme/peer-access') return json({ hat_id: 'acme', access: 'read', revision: 1 })
    if (path === '/api/session-defaults') return json({ agent: url.searchParams.get('agent'), revision: 0, config: {} })
    if (path === '/api/hats/acme/session-defaults') return url.searchParams.get('agent') === 'claude'
      ? json({ hat_id: 'acme', agent: 'claude', revision: 1, config: { model: 'claude-opus-5-5', mode: 'acceptEdits' } })
      : json({ code: 'not_found', message: 'none' }, 404)
    if (path === '/api/hats/acme/purge' && method === 'GET') return json({ hat_id: 'acme', purging: false, sessions: 14, running: [], rules: 3, recents: 2, unassigned: [], unassigned_count: 0, plugin_registrations: [], plugin_receipts: [] })
    if (path === '/api/hosts/dev/path-rules' && method === 'PUT') return json({ code: 'rules_changed', message: 'The folders changed since they were read.' }, 409)
    if (path === '/api/hosts/dev/path-rules') return json({ rules: [
      { id: 'r1', prefix: '/home/dev/acme', hat_id: 'acme', verified: true },
      { id: 'r2', prefix: '/home/dev/acme-infra', hat_id: 'acme', verified: true },
      { id: 'r3', prefix: '/home/dev/life', hat_id: 'private', verified: true },
    ], revision: 'rev-dev' })
    if (path === '/api/hosts/studio/path-rules') return json({ rules: [{ id: 'r4', prefix: '/Users/artur/work/acme', hat_id: 'acme', verified: false }], revision: 'rev-studio' })
    if (path.endsWith('/path-rules')) return json({ rules: [], revision: 'rev-0' })
    if (path === '/api/hats/resolve') return json({ canonical: '/home/dev/acme/platform', exists: true, is_dir: true, hat_id: 'acme', rule_id: 'r1' })
    if (path === '/api/hosts/dev' && method === 'PATCH') return json({ code: 'step_up_required', message: 'confirm' }, 403)
    if (path === '/api/mcp/connections' || path === '/api/delegation/attention') return json([])
    return json({ code: 'not_found', message: 'Unavailable in capture fixture' }, 404)
  })
  return async () => { for (const release of held) await release() }
}

async function fonts(page: Page) {
  await page.evaluate(async () => {
    for (const family of ['Inter', 'Roboto']) for (const weight of [400, 500, 600]) await document.fonts.load(`${weight} 16px "${family}"`, 'Settings')
    await document.fonts.ready
  })
}

let collector: Collector
test.beforeAll(async () => { if (captures) collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

for (const [width, theme] of [[1280, 'light'], [1280, 'dark'], [390, 'light']] as const) for (const screen of SCREENS) test(`capture ${screen} ${width} ${theme}`, async ({ browser }) => {
  test.skip(!captures, 'Set HENNERY_REDESIGN6_CAPTURES to a directory')
  test.skip(screen === 'phone-list' && width !== 390, 'the Settings list is the phone layout')
  const context = await browser.newContext({ viewport: { width, height: width === 390 ? 844 : 900 }, colorScheme: theme, reducedMotion: 'reduce' })
  await context.addInitScript((value: string) => localStorage.setItem('hennery.hat', value), 'acme')
  const release = await fixtures(context)
  try {
    const page = await context.newPage()
    await page.clock.setFixedTime(new Date(NOW))
    const path = screen === 'account' ? '/settings' : screen === 'browser' ? '/settings/browser'
      : screen === 'hat' || screen === 'hat-new' ? '/settings/hats/acme'
      : screen === 'hat-edit' || screen === 'hat-folders-changed' || screen === 'hat-delete' ? '/settings/hats/acme/edit'
      : screen === 'limits' ? '/settings/limits' : screen === 'worktrees' ? '/settings/worktrees'
      : screen === 'collector' ? '/settings/collector' : screen === 'step-up' ? '/settings/hosts' : screen === 'palette' ? '/sessions' : '/more'
    if (screen === 'palette') await page.route('**/api/view/sessions*', route => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify({ sessions: PALETTE_SESSIONS, epoch: 'fixture', revision: 1, waiting: 0, counts: { all: 2, waiting: 0, running: 1, hats: { acme: 2 } } }) }))
    await page.goto(collector.origin + path)
    await expect(page.locator('main')).toBeVisible()
    if (screen === 'account') await expect(page.getByText('MacBook Touch ID', { exact: true })).toBeVisible()
    else if (screen === 'browser') await expect(page.getByRole('switch', { name: 'Notifications in this browser', exact: true })).toBeVisible()
    else if (screen === 'hat') {
      await expect(page.getByRole('switch', { name: 'Start child sessions', exact: true })).toBeChecked()
      await expect(page.getByText('Set here: Model: claude-opus-5-5, Permission mode: acceptEdits, Only MCP configured in Hennery', { exact: true })).toBeVisible()
    } else if (screen === 'hat-edit') {
      await expect(page.getByText('/home/dev/acme-infra', { exact: true })).toBeVisible()
      await page.getByLabel('Test a path', { exact: true }).fill('~/acme/platform')
      await expect(page.getByRole('region', { name: 'Try a folder', exact: true }).getByRole('status')).toContainText('because of a folder rule')
    } else if (screen === 'hat-folders-changed') {
      await expect(page.getByText('/home/dev/acme-infra', { exact: true })).toBeVisible()
      await page.getByLabel('Folder', { exact: true }).fill('/home/dev/acme-billing')
      await page.getByRole('button', { name: 'Add folder', exact: true }).click()
      await expect(page.getByRole('dialog', { name: 'These folders changed meanwhile', exact: true })).toBeVisible()
    } else if (screen === 'hat-delete') {
      // The default hat cannot go: the fixture's Acme is it, so the dialog
      // is opened on the preview the API gives, with the row's reason shown.
      await expect(page.getByRole('button', { name: 'Delete hat', exact: true })).toBeDisabled()
      await page.evaluate(() => { const b = document.querySelector<HTMLButtonElement>('.sp-sec[aria-label="Delete"] button'); if (b) { b.disabled = false } })
      await page.getByRole('button', { name: 'Delete hat', exact: true }).click()
      await expect(page.getByRole('dialog', { name: 'Delete Acme for good?', exact: true })).toContainText('14 sessions')
    } else if (screen === 'hat-new') {
      await page.getByRole('button', { name: 'New hat', exact: true }).first().click()
      const dialog = page.getByRole('dialog', { name: 'New hat', exact: true })
      await dialog.getByLabel('Name', { exact: true }).fill('Club')
      await dialog.getByRole('button', { name: 'Colour 2', exact: true }).click()
      await dialog.getByLabel('Folder', { exact: true }).fill('/home/dev/club')
    } else if (screen === 'limits') await expect(page.getByRole('combobox', { name: 'Park idle sessions', exact: true })).toHaveValue('1800')
    else if (screen === 'worktrees') await expect(page.getByText('hennery/billing-webhook', { exact: true })).toBeVisible()
    else if (screen === 'collector') await expect(page.getByText('212 files, 48 MB', { exact: true })).toBeVisible()
    else if (screen === 'step-up') {
      await page.getByRole('combobox', { name: 'Default hat on dev-box', exact: true }).selectOption('private').catch(async () => {
        // The Hosts page is slice 6b's: until then the dialog is opened on
        // any stepped-up call.
        await page.evaluate(() => fetch('/api/hosts/dev', { method: 'PATCH', headers: { 'Content-Type': 'application/json' }, body: '{}' }))
      })
      await expect(page.getByRole('dialog', { name: 'Confirm it is you', exact: true })).toBeVisible().catch(() => {})
    } else if (screen === 'phone-list') await expect(page.getByText('2 passkeys, 2 devices', { exact: true })).toBeVisible()
    else if (screen === 'palette') {
      await expect(page.getByRole('link', { name: /Settlements domain placement/ })).toBeVisible()
      // The command host is lazy: its live region tells when the shortcut is wired.
      await expect(page.locator('.command-announcement')).toHaveCount(1)
      await page.getByRole('link', { name: 'Sessions', exact: true }).first().focus()
      await page.keyboard.press('Control+k')
      const input = page.getByRole('combobox', { name: 'Jump to a session or command', exact: true })
      await input.fill('sett')
      await expect(page.getByRole('option', { name: 'Settings', exact: true })).toBeVisible()
      await expect(page.getByRole('status').filter({ hasText: 'Session search complete.' })).toBeAttached()
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    await fonts(page)
    await mkdir(captures!, { recursive: true })
    await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`), fullPage: width === 390 })
  } finally { await release(); await context.close() }
})
