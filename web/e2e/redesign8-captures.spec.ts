// Opt-in screenshots of sign-in, setup and app access (redesign 2026-12 §2
// and §10): the sign-in card and its lockout, setup, the setup link page,
// the passkey offer, the collector not answering, a page that is not there,
// and the OAuth consent with the board's sample choices. Deterministic API
// fixtures; the real embedded bundle. Runs only with
// HENNERY_REDESIGN8_CAPTURES=<dir>.
import { expect, test, type BrowserContext, type Page } from '@playwright/test'
import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'

const captures = process.env.HENNERY_REDESIGN8_CAPTURES
type Screen = 'sign-in' | 'sign-in-wait' | 'setup' | 'setup-link' | 'setup-passkey' | 'collector-down' | 'not-found' | 'consent'
const SCREENS: Screen[] = ['sign-in', 'sign-in-wait', 'setup', 'setup-link', 'setup-passkey', 'collector-down', 'not-found', 'consent']
const ts = '2026-10-03T10:00:00Z'
const HATS = [
  { id: 'acme', name: 'Acme', colour: '#295eca', created_at: ts, default_for_new_hosts: true, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
  { id: 'private', name: 'Private', colour: '#0f7b1f', created_at: ts, default_for_new_hosts: false, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
  { id: 'robot', name: 'Robot', colour: '#a94c00', created_at: ts, default_for_new_hosts: false, purging: false, mcp_source_policy: 'legacy', mcp_policy_revision: 0 },
]
const host = (host_id: string, name: string, connected: boolean) => ({ host_id, name, platform: 'linux-x64', host_version: '0.17.0', capabilities: ['resolve_path'], default_hat_id: 'acme', workspace_roots: [], connected, created_at: ts, last_seen_at: ts, mcp_delivery: {}, mcp_source_policies: {} })
const HOSTS = [host('dev', 'dev-box', true), host('studio', 'studio', true), host('robot-dev', 'robot-dev', false)]
const CEREMONY = { ceremony_id: 'c-1', options: { publicKey: { challenge: 'AQID', allowCredentials: [], userVerification: 'required' } } }
const REQUEST = {
  request: { request_id: 'req-1', client_id: 'https://claude.ai/oauth/mcp-oauth-client-metadata', client_name: 'Claude', redirect_uri: 'https://claude.ai/api/mcp/auth_callback', resource: 'https://hennery.example.com/mcp/external/hennery', scope: 'hennery:discover hennery:sessions:read hennery:sessions:transcript hennery:sessions:control hennery:events:subscribe offline_access', expires_at: 4102444800 },
  hats: HATS.map(h => ({ id: h.id, name: h.name })), hosts: HOSTS.map(h => ({ id: h.host_id, name: h.name })),
}

async function fixtures(context: BrowserContext, screen: Screen) {
  const held: (() => Promise<void>)[] = []
  await context.route('**/api/**', async route => {
    const path = new URL(route.request().url()).pathname, method = route.request().method()
    const json = (body: unknown, status = 200, headers: Record<string, string> = {}) => route.fulfill({ status, contentType: 'application/json', headers, body: JSON.stringify(body) })
    if (path.startsWith('/api/stream/')) { held.push(() => route.abort().catch(() => {})); return }
    if (path === '/api/capabilities') return screen === 'collector-down' ? route.abort('connectionrefused') : json({ mode: 'full', features: ['sessions', 'hats', 'hosts', 'mcp_connections', 'session_defaults', 'web_push', 'skills', 'external_clients'], collector_version: '0.17.0', source_commit: null })
    if (path === '/api/auth/passkeys/login/start') return json(CEREMONY)
    if (path === '/api/auth/login') return json({ code: 'rate_limited', message: 'Too many attempts.' }, 429, { 'Retry-After': '48' })
    if (path === '/api/setup' && method === 'POST') return json({ public_url: 'https://hennery.example.com' }, 201)
    if (path === '/api/external-oauth/requests/req-1') return json(REQUEST)
    if (path === '/api/hats') return json(HATS)
    if (path === '/api/hosts') return json(HOSTS)
    if (path === '/api/view/sessions') return json({ sessions: [], epoch: 'fixture', revision: 1, waiting: 0, counts: { all: 0, waiting: 0, running: 0, hats: {} } })
    if (path === '/api/mcp/connections' || path === '/api/delegation/attention' || path === '/api/push/subscriptions') return json([])
    if (path === '/api/usage/accounts') return json({ accounts: [], hats: [], hosts_without_quota: [], generated_at: ts })
    return json({ code: 'not_found', message: 'Unavailable in capture fixture' }, 404)
  })
  return async () => { for (const release of held) await release() }
}

async function fonts(page: Page) {
  await page.evaluate(async () => {
    for (const family of ['Inter', 'Roboto']) for (const weight of [400, 500, 600]) await document.fonts.load(`${weight} 16px "${family}"`, 'Sign in')
    await document.fonts.ready
  })
}

const PATHS: Record<Screen, string> = { 'sign-in': '/login', 'sign-in-wait': '/login', setup: '/setup#capture-token', 'setup-link': '/setup', 'setup-passkey': '/setup#capture-token', 'collector-down': '/sessions', 'not-found': '/setings', consent: '/external-mcp/consent?request=req-1' }

let collector: Collector
test.beforeAll(async () => { if (captures) collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

for (const [width, theme] of [[1280, 'light'], [1280, 'dark'], [390, 'light']] as const) for (const screen of SCREENS) test(`capture ${screen} ${width} ${theme}`, async ({ browser }) => {
  test.skip(!captures, 'Set HENNERY_REDESIGN8_CAPTURES to a directory')
  test.skip(screen === 'not-found' && width === 390, 'the rail is a desktop layout')
  const context = await browser.newContext({ viewport: { width, height: width === 390 ? 844 : 900 }, colorScheme: theme, reducedMotion: 'reduce' })
  await context.addInitScript((value: string) => localStorage.setItem('hennery.hat', value), 'acme')
  const release = await fixtures(context, screen)
  try {
    const page = await context.newPage()
    await page.goto(collector.origin + PATHS[screen])
    if (screen === 'sign-in' || screen === 'sign-in-wait') {
      await expect(page.getByRole('button', { name: 'Sign in with passkey', exact: true })).toBeVisible()
      if (screen === 'sign-in-wait') {
        await page.getByLabel('Password', { exact: true }).fill('not the password')
        await page.getByRole('button', { name: 'Sign in', exact: true }).click()
        await expect(page.getByRole('alert')).toContainText('A passkey still works.')
        await expect(page.getByRole('button', { name: 'Sign in', exact: true })).toBeDisabled()
      }
    } else if (screen === 'setup') {
      await expect(page.getByLabel('First hat', { exact: true })).toHaveValue('Personal')
      await page.getByLabel('Password', { exact: true }).fill('longenough12')
      await page.getByLabel('Password again', { exact: true }).fill('longenough12')
      await page.getByLabel('Address', { exact: true }).fill('https://hennery.example.com')
    } else if (screen === 'setup-link') {
      await expect(page.getByRole('heading', { name: 'This page needs the setup link', exact: true })).toBeVisible()
    } else if (screen === 'setup-passkey') {
      await page.getByLabel('Password', { exact: true }).fill('longenough12')
      await page.getByLabel('Password again', { exact: true }).fill('longenough12')
      await page.getByRole('button', { name: 'Set up', exact: true }).click()
      await expect(page.getByRole('heading', { name: 'Hennery is ready', exact: true })).toBeVisible()
      await expect(page.getByRole('button', { name: 'Add passkey', exact: true })).toBeVisible()
    } else if (screen === 'collector-down') {
      await expect(page.getByRole('heading', { name: 'Hennery does not answer', exact: true })).toBeVisible()
      await expect(page.getByRole('status')).toContainText('Trying again in')
    } else if (screen === 'not-found') {
      await expect(page.getByRole('heading', { name: 'No page here', exact: true })).toBeVisible()
      await expect(page.getByText('/setings', { exact: true })).toBeVisible()
    } else {
      await expect(page.getByRole('heading', { name: 'Claude wants to use your Hennery', exact: true })).toBeVisible()
      // The board's sample: Acme on dev-box and studio, reading and control, 7 days.
      await page.getByRole('checkbox', { name: 'Acme', exact: true }).check()
      await page.getByRole('checkbox', { name: 'dev-box', exact: true }).check()
      await page.getByRole('checkbox', { name: 'studio', exact: true }).check()
      await page.getByLabel('Folder', { exact: true }).fill('/home/dev/platform')
      await page.getByLabel('Read conversations', { exact: true }).check()
      await page.getByLabel('Start and control sessions', { exact: true }).check()
      await expect(page.getByRole('button', { name: 'Allow access', exact: true })).toBeEnabled()
      await expect(page.locator('.cs-sum [aria-live="polite"]')).toHaveText('Claude can see, read and control sessions it starts, in Acme, on dev-box and studio, in /home/dev/platform, for 7 days.')
    }
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    await fonts(page)
    await mkdir(captures!, { recursive: true })
    // The page scrolls inside the app root, so a whole-page shot needs a viewport as tall as the page.
    const tall = await page.evaluate(() => Math.min(4000, Math.max(...Array.from(document.querySelectorAll('main, .auth'), el => el.scrollHeight))))
    if (tall > page.viewportSize()!.height) await page.setViewportSize({ width, height: tall })
    await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`) })
  } finally { await release(); await context.close() }
})
