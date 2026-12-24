// Opt-in measurement of the transcript with thousands of entries loaded
// (redesign 2026-12 §5.1, review point 8): a turn of 5,000 entries from
// the fixtures, every one loaded through the strip's jump, then how the
// scrolling runs (frame times while the transcript scrolls for two
// seconds) and how much heap the page holds. Prints and writes the numbers
// as JSON. Runs only with HENNERY_REDESIGN9_MEASURE=<dir>.
import { expect, test } from '@playwright/test'
import { mkdir, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'
import { routeHistory } from './history-fixtures'

const out = process.env.HENNERY_REDESIGN9_MEASURE
const ENTRIES = 5000

interface Frames { frames: number; mean: number; p95: number; max: number; over50: number }

// Exact heap sizes: without the flag Chromium rounds them to a bucket.
test.use({ launchOptions: { args: ['--enable-precise-memory-info'] } })

let collector: Collector
test.beforeAll(async () => { if (out) collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

test('5,000 entries loaded: scrolling and memory', async ({ browser }) => {
  test.skip(!out, 'Set HENNERY_REDESIGN9_MEASURE to a directory')
  test.setTimeout(300_000)
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, reducedMotion: 'reduce' })
  await context.addInitScript((value: string) => localStorage.setItem('hennery.hat', value), 'acme')
  const fixture = await routeHistory(context, { entries: ENTRIES, ended: true })
  const page = await context.newPage()
  const heap = () => page.evaluate(() => (performance as unknown as { memory?: { usedJSHeapSize: number } }).memory?.usedJSHeapSize ?? -1)
  const nodes = () => page.evaluate(() => document.querySelectorAll('*').length)
  const scrollFrames = (): Promise<Frames> => page.evaluate(() => new Promise<Frames>(done => {
    const el = document.querySelector<HTMLElement>('.transcript')!
    const times: number[] = []
    let last = performance.now()
    const start = last
    let direction = -1
    const step = (now: number) => {
      times.push(now - last); last = now
      el.scrollTop += direction * 600
      if (el.scrollTop <= 0) direction = 1
      if (el.scrollTop + el.clientHeight >= el.scrollHeight - 1) direction = -1
      if (now - start < 2000) requestAnimationFrame(step)
      else {
        const sorted = [...times].sort((a, b) => a - b)
        done({ frames: times.length, mean: times.reduce((a, b) => a + b, 0) / times.length, p95: sorted[Math.floor(sorted.length * 0.95)], max: sorted[sorted.length - 1], over50: times.filter(t => t > 50).length })
      }
    }
    requestAnimationFrame(step)
  }))
  try {
    await page.goto(`${collector.origin}/sessions/long`)
    await expect(page.locator('.entry').last()).toBeInViewport()
    const opened = { rows: await page.locator('.entry').count(), nodes: await nodes(), heap: await heap(), scroll: await scrollFrames() }
    // Everything, through the strip.
    const t0 = Date.now()
    await page.locator('.turn-strip-button').click()
    await expect(page.locator('.bubble.user')).toBeVisible({ timeout: 120_000 })
    await expect(page.getByRole('button', { name: 'Load older entries' })).toHaveCount(0)
    const jumpMs = Date.now() - t0
    await page.evaluate(() => new Promise(r => setTimeout(r, 500)))
    const loaded = { rows: await page.locator('.entry').count(), nodes: await nodes(), heap: await heap(), scroll: await scrollFrames() }
    // Back at the end, a new entry at a time: how long a stream item takes to show.
    await page.locator('.transcript').evaluate(el => { el.scrollTop = el.scrollHeight })
    const t1 = Date.now()
    await fixture.push([{ id: 'fresh', version: ENTRIES + 1, ts: new Date().toISOString(), turn_id: 't1', kind: 'message', text: 'A fresh entry at the end.' } as never])
    // Polled every frame, not at Playwright's growing intervals.
    await page.waitForFunction(() => document.body.textContent?.includes('A fresh entry at the end.'), undefined, { polling: 'raf' })
    const appendMs = Date.now() - t1
    const report = { entries: ENTRIES, pages: fixture.pages.length, jumpMs, appendMs, opened, loaded, heapMiB: { opened: opened.heap / 1048576, loaded: loaded.heap / 1048576 } }
    console.log(JSON.stringify(report, null, 2))
    await mkdir(resolve(out!), { recursive: true })
    await writeFile(resolve(out!, 'history-5000.json'), JSON.stringify(report, null, 2))
    expect(loaded.rows).toBeGreaterThanOrEqual(ENTRIES)
  } finally {
    await fixture.release()
    await context.close()
  }
})
