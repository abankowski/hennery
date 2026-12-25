// Usage on demand (plan 2026-12-25) against the real binary: two paired
// hosts, each running the scripted stand-in agent, and no session ever
// started. One agent reports its account and limits as Codex does; the
// other answers slowly and with nothing. The page shows the first as a
// card read from the host, names the second as not read, and Refresh
// shows it is running, then the same cards. Nothing is mocked.
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'
import { readFileSync, realpathSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { startCollector, type Collector } from './collector'
import { defaultHostDir, fakeAgent, testHost, type TestHost } from './host'

const PASSWORD = 'correct horse battery staple'

const REPORTING = {
  chunks: [],
  quota_status: { pools: [{ poolId: 'plan', label: 'Plan usage', meters: [{ meterId: 'five_hour', label: '5-hour limit', usedPercent: 62, window: 'PT5H', resetsAt: new Date(Date.now() + 3 * 3600_000).toISOString() }] }] },
  auth_status: { state: 'authenticated', accounts: [{ label: 'Claude Max', email: 'me@example.com', active: true, _meta: { claudeCode: { kind: 'claude_ai', plan: 'max' } } }] },
}
/** Slow, and with nothing to show: each answer after 1.5 s, and empty. */
const HOLLOW = { chunks: [], quota_status: { pools: [] }, quota_delay_ms: 1500 }

async function setup(page: Page, collector: Collector) {
  await page.goto(collector.setupLink)
  await page.getByLabel('Password', { exact: true }).fill(PASSWORD)
  await page.getByLabel('Password again', { exact: true }).fill(PASSWORD)
  await page.getByRole('button', { name: 'Set up', exact: true }).click()
  await page.getByRole('button', { name: 'Skip for now', exact: true }).click()
  await expect(page).toHaveURL(`${collector.origin}/sessions`)
}

async function pair(request: APIRequestContext, collector: Collector, host: TestHost, name: string) {
  const code = await (await request.post(`${collector.origin}/api/hosts/pairing-codes`, { headers: { origin: collector.origin } })).json()
  expect(await host.join(`hennery host join ${collector.origin} ${code.code}`, ['--name', name, '--no-runtime'])).toBe(0)
  const configPath = join(defaultHostDir(host.dir), 'host.toml')
  const config = readFileSync(configPath, 'utf8')
  writeFileSync(configPath, `workspace_roots = [${JSON.stringify(realpathSync(host.dir))}]\n${config}`)
  host.run()
  await expect(async () => {
    const hosts = await (await request.get(`${collector.origin}/api/hosts`)).json()
    expect(hosts.find((h: { name: string; connected: boolean }) => h.name === name && h.connected)).toBeTruthy()
  }).toPass({ timeout: 30_000 })
}

for (const [width, appearance] of [[1280, 'light'], [390, 'dark']] as const) {
  test(`usage is read from the hosts without a session at ${width}px ${appearance}`, async ({ browser }) => {
    const collector = await startCollector()
    const reporting = testHost(fakeAgent('claude', REPORTING))
    const hollow = testHost(fakeAgent('codex', HOLLOW))
    const context = await browser.newContext({ baseURL: collector.origin, viewport: { width, height: width < 768 ? 844 : 900 }, reducedMotion: 'reduce', colorScheme: appearance })
    const page = await context.newPage()
    try {
      await setup(page, collector)
      await pair(context.request, collector, reporting, 'dev-box')
      await pair(context.request, collector, hollow, 'studio')
      await page.goto('/settings/usage')
      // The card, read from the host after it connected: no session exists.
      const card = page.getByRole('region', { name: 'Claude Max', exact: true })
      await expect(card).toBeVisible()
      await expect(card.getByRole('meter', { name: '5 hours' })).toHaveAttribute('aria-valuenow', '62')
      await expect(card.getByText(/^Reported /)).toBeVisible()
      expect(await (await context.request.get(`${collector.origin}/api/sessions`)).json()).toMatchObject({ sessions: [] })
      // The slow, empty agent on the other host: named, once the read ends.
      const status = page.getByRole('status')
      await expect(status).toHaveText('Could not read Codex on studio.', { timeout: 20_000 })
      const table = page.getByRole('table', { name: 'Accounts by hat' })
      await expect(table.getByRole('row').filter({ hasText: 'dev-box' })).toContainText('Max, me@example.com')
      // Refresh shows it is running, then the same card, and the failure again.
      const refresh = page.getByRole('button', { name: 'Refresh', exact: true })
      await refresh.click()
      const running = page.getByRole('button', { name: 'Refreshing…', exact: true })
      await expect(running).toBeDisabled()
      await expect(running).toHaveAttribute('aria-busy', 'true')
      await expect(status).toHaveText('Reading the limits from the hosts…')
      await expect(refresh).toBeEnabled({ timeout: 20_000 })
      await expect(status).toHaveText('Could not read Codex on studio.')
      await expect(card.getByRole('meter', { name: '5 hours' })).toHaveAttribute('aria-valuenow', '62')
      // The rail takes the same reading, and the page keeps its width.
      if (width >= 768) await expect(page.getByRole('region', { name: 'Usage by account' }).getByRole('link', { name: /^Claude Max, 62% of 5-hour limit used/ })).toBeVisible()
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    } finally {
      await context.close()
      await Promise.all([reporting.stop(), hollow.stop()])
      await collector.stop()
    }
  })
}
