// Opt-in screenshots of the agents-on-hosts screens (redesign 2026-12
// §9.1), for comparison with the boards GrokOff, GrokSetup, GrokSetupDark,
// GrokFail, GrokPhone, CodexOff, AgentAll, SettingsHosts, HostsPhone and
// SettingsPhone. Deterministic API fixtures; the real embedded bundle. Runs
// only with HENNERY_AGENTS_CAPTURES=<dir>.
import { expect, test, type BrowserContext, type Page } from '@playwright/test'
import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'
import type { AgentReport, HostItem } from '../src/generated/protocol'

const captures = process.env.HENNERY_AGENTS_CAPTURES
const ts = '2026-10-20T14:10:00Z'
type Screen = 'grok-off' | 'grok-setup' | 'grok-turned-off' | 'grok-fail' | 'codex-off' | 'agent-all' | 'settings-hosts' | 'settings-phone'
const SHOTS: [Screen, number, 'light' | 'dark'][] = [
  ['grok-off', 1280, 'light'], ['grok-setup', 1280, 'light'], ['grok-setup', 1280, 'dark'], ['grok-turned-off', 1280, 'light'], ['grok-fail', 1280, 'light'], ['grok-setup', 390, 'light'],
  ['codex-off', 1280, 'light'], ['agent-all', 1280, 'light'], ['settings-hosts', 1280, 'light'], ['settings-hosts', 390, 'light'], ['settings-phone', 390, 'light'],
]

const report = (agent: string, patch: Partial<AgentReport> = {}): AgentReport => ({ agent, enabled: true, state: 'ready', launchable: true, auth: 'ok', own_cli: false, mcp_isolation: agent === 'claude' ? 'claude_strict' : 'none', runtime_profile: agent === 'claude' ? 'claude' : agent === 'codex' ? 'codex' : 'generic', version: agent === 'claude' ? '2.1.0' : agent === 'codex' ? '0.180.0' : '1.0.116', ...patch })
const grokOff = report('grok', { enabled: false, state: 'off', launchable: false, auth: 'unknown', download_size: 62 * 1024 * 1024 })
const host = (id: string, name: string, platform: string, patch: Partial<HostItem>): HostItem => ({ host_id: id, name, platform, host_version: '0.19.0', capabilities: ['images', 'files', 'park', 'workspaces', 'resolve_path', 'mcp_servers', 'agent_switch'], default_hat_id: 'acme', workspace_roots: ['/home/dev'], connected: true, created_at: '2026-10-03T10:00:00Z', last_seen_at: ts, mcp_delivery: { claude: 'isolated', codex: 'default_hat_only' }, agents_fixed: false, agents_reported_at: ts, ...patch })
const hatsOf = () => [{ id: 'acme', name: 'Acme', colour: '#3b6fd4', created_at: ts, default_for_new_hosts: true }, { id: 'private', name: 'Private', colour: '#2b9a7a', created_at: ts, default_for_new_hosts: false }, { id: 'robot', name: 'Robot', colour: '#b45309', created_at: ts, default_for_new_hosts: false }]

function hostsOf(screen: Screen): HostItem[] {
  const base = [report('claude'), report('codex')]
  const robot = host('robot', 'robot-dev', 'linux', { connected: false, last_seen_at: '2026-10-20T17:20:00Z', default_hat_id: 'robot', host_version: '0.16.2', capabilities: ['images', 'resolve_path', 'mcp_servers'], agents: undefined, agents_fixed: undefined, agents_reported_at: undefined })
  switch (screen) {
    case 'grok-off': return [host('dev', 'dev-box', 'linux', { agents: [...base, grokOff] }), host('studio', 'studio', 'darwin-arm64', { agents: [...base, grokOff], default_hat_id: 'private' }), robot]
    // A first download as the host reports it: `enabled` is the switch
    // it lands with (true; false once turned off meanwhile).
    case 'grok-setup': case 'grok-turned-off': return [
      host('dev', 'dev-box', 'linux', { agents: [...base, report('grok', { enabled: screen === 'grok-setup', state: 'downloading', launchable: false, auth: 'unknown', download_size: 62 * 1024 * 1024, progress: { done: 38 * 1024 * 1024, total: 62 * 1024 * 1024 } })] }),
      host('studio', 'studio', 'darwin-arm64', { agents: [...base, report('grok', { auth: 'missing' })], default_hat_id: 'private' }),
      robot,
    ]
    case 'grok-fail': return [
      host('dev', 'dev-box', 'linux', { agents: [...base, report('grok', { enabled: false, state: 'failed', launchable: false, auth: 'unknown', download_size: 62 * 1024 * 1024, note: 'dev-box could not reach registry.npmjs.org. Check its network connection.' })] }),
      host('studio', 'studio', 'darwin-arm64', { agents: [...base, report('grok')], default_hat_id: 'private' }),
      { ...robot, connected: true },
    ]
    case 'codex-off': return [host('dev', 'dev-box', 'linux', { agents: [...base, grokOff] }), host('studio', 'studio', 'darwin-arm64', { agents: [...base, grokOff], default_hat_id: 'private' }), robot]
    default: return [host('dev', 'dev-box', 'linux', { agents: [...base, grokOff], host_version: '0.17.0' }), host('studio', 'studio', 'darwin-arm64', { agents: [...base, grokOff], default_hat_id: 'private', host_version: '0.17.0' }), robot]
  }
}

const session = (id: string, host_id: string, agent: string) => ({ session_id: id, title: `Session ${id}`, host_id, agent, cwd: '/home/dev/projects/platform', hat_id: 'acme', lifecycle: 'active', activity: 'running', presumed_parked: false, question_waits: false, operator_attention: 0, created_at: ts, last_event_at: ts })

async function fixtures(context: BrowserContext, screen: Screen, origin: string) {
  const held: (() => Promise<void>)[] = []
  const hosts = hostsOf(screen)
  const sessions = screen === 'codex-off' ? [session('s1', 'studio', 'codex'), session('s2', 'studio', 'codex'), session('s3', 'dev', 'claude'), session('s4', 'dev', 'claude')] : []
  await context.route('**/api/**', async route => {
    const url = new URL(route.request().url()), path = url.pathname
    const json = (body: unknown, status = 200) => route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(body) })
    if (path.startsWith('/api/stream/')) { held.push(() => route.abort().catch(() => {})); return }
    if (path === '/api/capabilities') return json({ mode: 'full', features: ['sessions', 'hats', 'hosts', 'mcp_connections', 'session_defaults', 'skills', 'web_push'] })
    if (path === '/api/hats') return json(hatsOf())
    if (path === '/api/hosts') return json(hosts)
    if (path === '/api/view/sessions') return json({ sessions, epoch: 'fixture', revision: 1, waiting: 2, counts: { all: sessions.length, waiting: 2, running: sessions.length, hats: {} } })
    if (path === '/api/settings') return json({ public_url: origin })
    if (path === '/api/session-defaults') return json({ agent: url.searchParams.get('agent'), revision: 2, config: url.searchParams.get('agent') === 'claude' ? { model: 'opus' } : {} })
    if (/^\/api\/hats\/[^/]+\/session-defaults$/.test(path)) return json({ code: 'not_found', message: 'none' }, 404)
    if (path.endsWith('/projects')) return json({ home: '/home/dev', recents_hat_id: 'acme', recents: [], items: [], partial: false })
    if (path.endsWith('/runtime-catalog')) {
      const h = path.split('/')[3]
      const select = (id: string, name: string, values: string[], current: string) => ({ id, name, category: id === 'effort' ? 'thought_level' : id, type: 'select', currentValue: current, options: values.map(value => ({ value, name: value })) })
      return json({ agent: 'claude', adapter_revision: 'r1', config_options: [select('model', 'Model', ['sonnet', 'opus'], h === 'studio' ? 'opus' : 'sonnet'), select('mode', 'Permission mode', ['default', 'plan', 'bypassPermissions'], 'default'), select('effort', 'Effort', ['low', 'medium', 'high'], h === 'robot' ? 'low' : 'medium')], defaults: { model: h === 'studio' ? 'opus' : 'sonnet', mode: 'default', axes: { effort: h === 'robot' ? 'low' : 'medium', fast: false } }, security: { known: true, axes: { mode: ['default', 'plan'] } }, freshness: 'fresh', saved_at: 1760969400 })
    }
    if (path === '/api/auth/passkeys') return json([{ id: 'k1', label: 'MacBook', created_at: ts, last_used_at: ts }, { id: 'k2', label: 'Phone', created_at: ts, last_used_at: ts }])
    if (path === '/api/auth/sessions') return json([{ id: 'a1', user_agent: 'Mozilla/5.0 Chrome', current: true, last_seen_at: ts, expires_at: '2026-11-20T14:10:00Z' }, { id: 'a2', user_agent: 'Mozilla/5.0 Safari', current: false, last_seen_at: ts, expires_at: '2026-11-20T14:10:00Z' }])
    if (path === '/api/external-clients') return json([{ revoked: false }, { revoked: false }])
    if (path === '/api/workspaces') return json([{ state: 'blocked', users: 0 }])
    if (path === '/api/usage/accounts') return json({ accounts: [], hats: [] })
    if (path.endsWith('/path-rules')) return json({ rules: [], revision: 'rev-0' })
    if (path === '/api/mcp/connections' || path === '/api/delegation/attention' || path === '/api/push/devices') return json([])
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

for (const [screen, width, theme] of SHOTS) test(`capture ${screen} ${width} ${theme}`, async ({ browser }) => {
  test.skip(!captures, 'Set HENNERY_AGENTS_CAPTURES to a directory')
  const context = await browser.newContext({ viewport: { width, height: width === 390 ? 844 : 900 }, colorScheme: theme, reducedMotion: 'reduce' })
  const release = await fixtures(context, screen, collector.origin)
  try {
    const page = await context.newPage()
    await page.clock.setFixedTime(new Date('2026-10-20T17:32:00Z'))
    const route = screen === 'settings-hosts' ? '/settings/hosts' : screen === 'settings-phone' ? '/more' : screen === 'agent-all' ? '/settings/agents/claude' : screen === 'codex-off' ? '/settings/agents/codex?tab=hosts' : screen === 'grok-fail' ? '/settings/agents/grok?tab=hosts' : '/settings/agents/grok'
    await page.goto(collector.origin + route)
    await expect(page.locator('main')).toBeVisible()
    if (screen.startsWith('grok')) {
      await expect(page.getByRole('list', { name: 'Grok on each host', exact: true })).toBeVisible()
      if (screen === 'grok-setup') await expect(page.getByText('hennery host login grok', { exact: true })).toBeVisible()
      if (screen === 'grok-fail') await expect(page.getByRole('button', { name: 'Try again', exact: true })).toBeVisible()
    }
    if (screen === 'codex-off') {
      const row = page.getByRole('list', { name: 'Codex on each host', exact: true }).getByRole('listitem', { name: 'studio', exact: true })
      await expect(row).toContainText('2 sessions are using it.')
      await row.getByRole('switch', { name: 'Codex on studio', exact: true }).click()
      await expect(page.getByRole('dialog', { name: 'Turn off Codex on studio?', exact: true })).toBeVisible()
    }
    if (screen === 'agent-all') await expect(page.getByRole('navigation', { name: 'Where these settings apply', exact: true }).getByRole('link', { name: 'Hosts', exact: true })).toBeVisible()
    if (screen === 'settings-hosts') await expect(page.getByRole('listitem', { name: 'dev-box', exact: true })).toContainText('Runs Claude, Codex')
    if (screen === 'settings-phone') await expect(page.getByRole('link', { name: /^Grok/ })).toContainText('Not on any host')
    await fonts(page)
    await mkdir(captures!, { recursive: true })
    await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`), fullPage: width === 390 })
  } finally { await release(); await context.close() }
})
