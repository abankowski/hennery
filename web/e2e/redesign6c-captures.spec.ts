// Opt-in screenshots of the agent pages (redesign 2026-12 §9): Claude for
// all hats, in one hat and compared, Codex in a hat. Deterministic API
// fixtures; the real embedded bundle. Runs only with
// HENNERY_REDESIGN6C_CAPTURES=<dir>.
import { expect, test, type BrowserContext, type Page } from '@playwright/test'
import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'

const captures = process.env.HENNERY_REDESIGN6C_CAPTURES
const NOW = Date.parse('2026-10-20T14:32:00Z')
const iso = (minutesAgo: number) => new Date(NOW - minutesAgo * 60000).toISOString()
const secondsAgo = (minutes: number) => Math.floor(NOW / 1000) - minutes * 60
const ts = '2026-10-03T10:00:00Z'
type Screen = 'agent-all' | 'agent-hat' | 'agent-compare' | 'agent-codex'
const SCREENS: Screen[] = ['agent-all', 'agent-hat', 'agent-compare', 'agent-codex']
const PATH: Record<Screen, string> = { 'agent-all': '/settings/agents/claude', 'agent-hat': '/settings/agents/claude?hat=acme', 'agent-compare': '/settings/agents/claude?tab=compare', 'agent-codex': '/settings/agents/codex?hat=robot' }

const hat = (id: string, name: string, colour: string, over: Record<string, unknown> = {}) => ({ id, name, colour, created_at: ts, default_for_new_hosts: id === 'acme', purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0, ...over })
const HATS = [
  hat('acme', 'Acme', '#295eca', { mcp_source_overrides: { claude: { policy: 'managed_only', revision: 1 } } }),
  hat('private', 'Private', '#0f7b1f'),
  hat('robot', 'Robot', '#a94c00', { mcp_source_overrides: { claude: { policy: 'managed_plus_native', revision: 1 } } }),
]
const host = (host_id: string, name: string, over: Record<string, unknown>) => ({ host_id, name, platform: 'linux-x64', host_version: '0.17.0', capabilities: ['resolve_path', 'workspaces', 'files', 'mcp_servers', 'skills'], default_hat_id: 'acme', workspace_roots: ['/home/dev'], connected: true, created_at: ts, last_seen_at: iso(1), mcp_delivery: { claude: 'isolated', codex: 'isolated' }, mcp_source_policies: { claude: ['managed_only', 'managed_plus_native'], codex: ['managed_only', 'managed_plus_native'] }, ...over })
const HOSTS = [
  host('dev', 'dev-box', {}),
  host('studio', 'studio', { platform: 'darwin-arm64', default_hat_id: 'private' }),
  host('robot-dev', 'robot-dev', { default_hat_id: 'robot', connected: false, last_seen_at: iso(60 * 24 * 3) }),
]
const select = (id: string, name: string, values: [string, string][], current: string, category?: string) => ({ id, name, category, type: 'select', currentValue: current, options: values.map(([value, label]) => ({ value, name: label })) })
const claudeOptions = (model: string) => [
  select('model', 'Model', [['opus', 'Opus'], ['sonnet', 'Sonnet'], ['haiku', 'Haiku']], model, 'model'),
  select('mode', 'Permission mode', [['default', 'Default'], ['acceptEdits', 'Accept edits'], ['plan', 'Plan'], ['bypassPermissions', 'Bypass permissions']], 'default', 'mode'),
  select('effort', 'Effort', [['low', 'Low'], ['medium', 'Medium'], ['high', 'High']], 'medium', 'thought_level'),
  { id: 'fast', name: 'Fast mode', type: 'boolean', currentValue: false },
]
const codexOptions = (models: [string, string][]) => [
  select('model', 'Model', models, models[0][0], 'model'),
  select('mode', 'Approval mode', [['auto', 'Auto'], ['read_only', 'Read only'], ['full_access', 'Full access']], 'auto', 'mode'),
  select('reasoning_effort', 'Reasoning effort', [['low', 'Low'], ['medium', 'Medium'], ['high', 'High']], 'medium', 'thought_level'),
]
const CATALOGS: Record<string, unknown> = {
  'dev:claude': { agent: 'claude', adapter_revision: 'claude-1', freshness: 'cached', saved_at: secondsAgo(2), config_options: claudeOptions('sonnet'), defaults: { model: 'sonnet', mode: 'default', axes: { effort: 'medium', fast: false } }, security: { known: true, axes: { mode: ['default', 'plan'] } } },
  'studio:claude': { agent: 'claude', adapter_revision: 'claude-1', freshness: 'cached', saved_at: secondsAgo(2), config_options: claudeOptions('opus'), defaults: { model: 'opus', mode: 'default', axes: { effort: 'medium', fast: false } }, security: { known: true, axes: { mode: ['default', 'plan'] } } },
  'dev:codex': { agent: 'codex', adapter_revision: 'codex-1', freshness: 'cached', saved_at: secondsAgo(2), config_options: codexOptions([['gpt-5-codex', 'gpt-5-codex'], ['gpt-5', 'gpt-5']]), defaults: { model: 'gpt-5-codex', mode: 'auto', axes: { reasoning_effort: 'medium' } }, security: { known: true, axes: { mode: ['auto', 'read_only'] } } },
  'studio:codex': { agent: 'codex', adapter_revision: 'codex-1', freshness: 'cached', saved_at: secondsAgo(2), config_options: codexOptions([['gpt-5', 'gpt-5']]), defaults: { model: 'gpt-5', mode: 'auto', axes: { reasoning_effort: 'medium' } }, security: { known: true, axes: { mode: ['auto', 'read_only'] } } },
}
const ALL_HATS: Record<string, unknown> = { claude: { model: 'opus' }, codex: {} }
const DEFAULTS: Record<string, unknown> = {
  'acme:claude': { mode: 'bypassPermissions' },
  'private:claude': { model: 'haiku' },
  'robot:claude': { protocol: 'v2-v1', axes: { effort: 'high' } },
  'acme:codex': {}, 'private:codex': {},
  'robot:codex': { model: 'gpt-5-codex', mode: 'read_only' },
}

async function fixtures(context: BrowserContext) {
  const held: (() => Promise<void>)[] = []
  await context.route('**/api/**', async route => {
    const url = new URL(route.request().url()), path = url.pathname, method = route.request().method()
    const json = (body: unknown, status = 200) => route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) })
    if (path.startsWith('/api/stream/')) { held.push(() => route.abort().catch(() => {})); return }
    if (path === '/api/capabilities') return json({ mode: 'full', features: ['sessions', 'hats', 'hosts', 'mcp_connections', 'session_defaults', 'web_push', 'skills', 'external_clients', 'native_work'] })
    if (path === '/api/hats') return json(HATS)
    if (path === '/api/hosts') return json(HOSTS)
    if (path === '/api/usage/accounts') return json({ accounts: [], hats: [], hosts_without_quota: [], generated_at: iso(0) })
    if (path === '/api/view/sessions') return json({ sessions: [], epoch: 'fixture', revision: 1, waiting: 0, counts: { all: 0, waiting: 0, running: 0, hats: {} } })
    if (path === '/api/mcp/connections') return json([])
    const projects = /^\/api\/hosts\/([^/]+)\/projects$/.exec(path)
    if (projects) return json({ home: '/home/dev', recents_hat_id: 'acme', recents: [], items: [] })
    const catalog = /^\/api\/hosts\/([^/]+)\/runtime-catalog$/.exec(path)
    if (catalog) {
      const found = CATALOGS[`${catalog[1]}:${url.searchParams.get('agent')}`]
      return found ? json(method === 'POST' ? { ...(found as object), freshness: 'fresh', saved_at: undefined } : found) : json({ code: 'not_found', message: 'none' }, 404)
    }
    if (path === '/api/session-defaults') { const agent = url.searchParams.get('agent') ?? ''; return ALL_HATS[agent] ? json({ agent, revision: 2, config: ALL_HATS[agent] }) : json({ code: 'not_found', message: 'none' }, 404) }
    const defaults = /^\/api\/hats\/([^/]+)\/session-defaults$/.exec(path)
    if (defaults) { const config = DEFAULTS[`${defaults[1]}:${url.searchParams.get('agent')}`]; return config ? json({ hat_id: defaults[1], agent: url.searchParams.get('agent'), revision: 3, config }) : json({ code: 'not_found', message: 'none' }, 404) }
    if (path === '/api/delegation/attention' || path === '/api/push/subscriptions') return json([])
    return json({ code: 'not_found', message: 'Unavailable in capture fixture' }, 404)
  })
  return async () => { for (const release of held) await release() }
}

async function fonts(page: Page) {
  await page.evaluate(async () => {
    for (const family of ['Inter', 'Roboto']) for (const weight of [400, 500, 600]) await document.fonts.load(`${weight} 16px "${family}"`, 'Claude')
    await document.fonts.ready
  })
}

let collector: Collector
test.beforeAll(async () => { if (captures) collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

for (const [width, theme] of [[1280, 'light'], [1280, 'dark'], [390, 'light']] as const) for (const screen of SCREENS) test(`capture ${screen} ${width} ${theme}`, async ({ browser }) => {
  test.skip(!captures, 'Set HENNERY_REDESIGN6C_CAPTURES to a directory')
  const context = await browser.newContext({ viewport: { width, height: width === 390 ? 844 : 900 }, colorScheme: theme, reducedMotion: 'reduce' })
  await context.addInitScript((value: string) => localStorage.setItem('hennery.hat', value), 'acme')
  const release = await fixtures(context)
  try {
    const page = await context.newPage()
    await page.clock.setFixedTime(new Date(NOW))
    await page.goto(collector.origin + PATH[screen])
    await expect(page.locator('main')).toBeVisible()
    const hosts = page.getByRole('table', { name: 'What each host uses', exact: true })
    if (screen === 'agent-all') {
      await expect(page.getByRole('heading', { level: 1, name: 'Claude', exact: true })).toBeVisible()
      const form = page.getByRole('region', { name: 'Claude for all hats', exact: true })
      await expect(form.getByLabel('Model', { exact: true })).toHaveValue('opus')
      await expect(form.getByLabel('Permission mode', { exact: true })).toHaveValue('')
      await expect(hosts.getByRole('row', { name: /^dev-box / })).toContainText('2 min ago')
      await expect(hosts.getByRole('row', { name: /^robot-dev / })).toContainText('Offline, 3 days ago')
      if (width === 1280) await expect(page.getByRole('link', { name: 'Acme 2 own values', exact: true })).toBeVisible()
    }
    if (screen === 'agent-hat') {
      const form = page.getByRole('region', { name: 'Claude in Acme', exact: true })
      await expect(form.getByLabel('Permission mode', { exact: true })).toHaveValue('bypassPermissions')
      await expect(form.getByText('New Claude sessions in Acme act without asking you first.', { exact: true })).toBeVisible()
      await expect(form.getByLabel('MCP servers', { exact: true })).toHaveValue('managed_only')
      await expect(page.getByRole('table', { name: 'Result per host', exact: true }).getByRole('row', { name: /^studio / })).toContainText('Bypass permissions')
    }
    if (screen === 'agent-compare') {
      const table = page.getByRole('table', { name: 'All settings, all hats', exact: true })
      await expect(table.getByRole('row', { name: /^Model / })).toContainText('Haiku')
      await expect(table.getByRole('row', { name: /^Protocol \(ACP\) / })).toContainText('v2, fall back to v1')
    }
    if (screen === 'agent-codex') {
      const form = page.getByRole('region', { name: 'Codex in Robot', exact: true })
      await expect(form.getByLabel('Approval mode', { exact: true })).toHaveValue('read_only')
      await expect(form.getByText(/^Not offered on studio any more\./)).toBeVisible()
      await expect(page.getByRole('table', { name: 'Result per host', exact: true }).getByRole('row', { name: /^studio / })).toContainText('Saved value missing')
    }
    await expect(page.getByRole('button', { name: 'Read hosts again', exact: true })).toBeEnabled()
    await fonts(page)
    await mkdir(resolve(captures!), { recursive: true })
    await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`), fullPage: true })
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
  } finally { await release(); await context.close() }
})
