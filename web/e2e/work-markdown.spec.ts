import { expect, test } from '@playwright/test'
import { startCollector, type Collector } from './collector'

let app: Collector | undefined
let origin = process.env.HENNERY_WEB_TEST_ORIGIN
// The optional origin allows this UI-only test to use Vite without a Rust rebuild.
test.beforeAll(async () => { if (!origin) { app = await startCollector(); origin = app.origin } })
test.afterAll(async () => { await app?.stop() })

for (const width of [390, 1440]) {
  test(`Work messages and raw editors at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 })
    const path = '/api/hats/demo/tickets/task'
    const message = 'Please choose **a build**.\n\n- [Build log](https://example.com/build)\n- Inspect `src/work_item.rs`\n\n```text\n' + 'long command '.repeat(60) + '\n```\n\nhttps://example.com/' + 'long-path'.repeat(40) + '\n\n<img src=x onerror=alert(1)>'
    const legacy = 'Old result first line\nSecond line: /tmp/work_item.rs\n\nLiteral <status> remains visible.'
    let ticket = { id: 'task', hat_id: 'demo', project: 'default', title: 'Synthetic Work ticket', original_request: 'Verify builds', description: 'Existing task', authority: '', criteria: [{ text: 'Build checked', evidence: message }], steps: [], labels: [], dependencies: [], priority: 2, parent_id: null, milestone: null, source: null, status: 'blocked', next_action: message, result: legacy, version: 3, created_at: 1, updated_at: 2, reviewed_version: 1, archived: false }
    let writes = 0
    await page.route(origin + '/api/**', async route => {
      const url = new URL(route.request().url())
      const json = (value: unknown) => route.fulfill({ json: value })
      if (route.request().method() === 'PATCH' && url.pathname === path) {
        writes++
        const body = route.request().postDataJSON()
        expect(body.criteria[0].evidence).toBe(message)
        ticket = { ...ticket, criteria: body.criteria, version: 4 }
        return json(ticket)
      }
      if (url.pathname === '/api/usage/accounts') return json({ accounts: [], hats: [], hosts_without_quota: [], generated_at: '2026-01-01T00:00:00Z' })
      if (url.pathname === '/api/capabilities') return json({ mode: 'full', features: ['native_work'] })
      if (url.pathname === '/api/hats') return json([{ id: 'demo', name: 'Demo', colour: '#8a3cbd' }])
      if (url.pathname === '/api/hosts') return json([])
      if (url.pathname === path) return json(ticket)
      if (url.pathname.endsWith('/tickets')) return json({ tickets: [ticket], next_cursor: null })
      if (url.pathname.endsWith('/execution')) return json({ enabled: true, attempts: [{ generation: 1, phase: 'blocked', started_at: 1, session_id: null, checkpoint: message }], uncertain_effect: false })
      if (url.pathname.endsWith('/sources')) return json({ sources: [] })
      if (url.pathname.endsWith('/results')) return json({ results: [], next_before: null })
      if (url.pathname.endsWith('/work-rules')) return json({ rules: [] })
      if (url.pathname.endsWith('/ticket-categories')) return json({ labels: [], milestones: [] })
      if (url.pathname.startsWith('/api/stream/')) return route.abort()
      return json({ sessions: [], epoch: 'test', revision: 1, waiting: 0 })
    })
    await page.goto(origin + '/work?hat=demo&ticket=task')
    const question = page.locator('.wk-dec-head .work-markdown')
    await expect(question.locator('strong')).toHaveText('a build')
    await expect(question.getByRole('link', { name: 'Build log' })).toHaveAttribute('rel', 'noopener noreferrer')
    await expect(question.locator('img')).toHaveCount(0)
    await expect(question).toContainText('<img src=x onerror=alert(1)>')
    await expect(page.getByLabel('Answer', { exact: true })).toBeVisible()
    await expect(page.getByText('Literal <status> remains visible.', { exact: true })).toBeVisible()
    expect(await page.locator('.wk-page').evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true)
    expect(await question.evaluate(el => el.getBoundingClientRect().width <= 760)).toBe(true)
    const answer = page.getByLabel('Answer', { exact: true })
    const answerWidth = await answer.evaluate(el => el.getBoundingClientRect().width)
    const cardWidth = await page.locator('.work-question').evaluate(el => el.getBoundingClientRect().width)
    expect(answerWidth).toBeGreaterThan(cardWidth - 60)
    await page.locator('.work-question').screenshot({ path: test.info().outputPath(`question-${width}.png`) })
    const result = page.locator('.wk-sec').filter({ has: page.getByRole('heading', { name: 'Previous result', exact: true }) })
    await result.screenshot({ path: test.info().outputPath(`result-${width}.png`) })
    const code = question.locator('pre')
    expect(await code.evaluate(el => el.scrollWidth > el.clientWidth)).toBe(true)
    await page.getByRole('button', { name: 'Edit evidence', exact: true }).click()
    await expect(page.getByLabel('Evidence', { exact: true })).toHaveValue(message)
    await page.getByRole('button', { name: 'Save evidence', exact: true }).click()
    await expect(page.getByRole('button', { name: 'Edit evidence', exact: true })).toBeVisible()
    expect(writes).toBe(1)
    await expect(question.locator('strong')).toHaveText('a build')
    await page.screenshot({ path: test.info().outputPath(`work-${width}.png`), fullPage: true })
  })
}
