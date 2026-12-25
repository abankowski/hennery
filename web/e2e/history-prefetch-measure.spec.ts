// What the pages read in the background cost (useHistoryPrefetch): a
// session of thousands of entries, long tool outputs among them, served
// to the built UI from the history fixtures, on a desktop and on a phone
// (a narrow view, the CPU slowed 4×), measured before and after:
//
// - time to the first rows: from the navigation to two frames after the
//   first row is in the DOM, and from the first page's answer to the same;
// - the pages after the first: how long till they are all in, the longest
//   task of the main thread meanwhile (what a keystroke or a scroll could
//   wait), and how many tasks were long;
// - the DOM: nodes and rows at the first rows and after the pages;
// - the end stays the end: the gap under the view after the pages;
// - scrolling up through what is loaded afterwards: frame gaps.
//
// No server: `dist/` (or `HENNERY_DIST`) is served from `page.route`, the
// API from `routeHistory`. A build from before the background pages has
// none to wait for: `HENNERY_PREFETCH_BASELINE=1` loads the same two pages
// by clicking "Load older entries" twice instead, so the cost of the pages
// themselves is read against the same work done on demand. A timing on a
// shared runner says little, so this runs only when asked:
// `HENNERY_PREFETCH_MEASURE=1 pnpm exec playwright test history-prefetch-measure`
// after `pnpm build`, with the flake's browsers.
import { expect, test, type Page } from '@playwright/test'
import { existsSync, readFileSync } from 'node:fs'
import { loadavg } from 'node:os'
import { extname, join, resolve } from 'node:path'
import { routeHistory } from './history-fixtures'

test.skip(!process.env.HENNERY_PREFETCH_MEASURE, 'a measurement: set HENNERY_PREFETCH_MEASURE=1 to take it')
test.describe.configure({ mode: 'serial', timeout: 300_000 })

const ORIGIN = 'http://hennery.test'
const DIST = resolve(process.cwd(), process.env.HENNERY_DIST ?? 'dist')
const BASELINE = !!process.env.HENNERY_PREFETCH_BASELINE
const ENTRIES = 3000
const LONG_OUTPUT = 6000
const PAGES = 2
const RUNS = Number(process.env.HENNERY_PREFETCH_RUNS ?? 3)
const SCROLL_FRAMES = 120
const SCROLL_STEP = 300

const TYPES: Record<string, string> = {
  '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml',
  '.png': 'image/png', '.ico': 'image/x-icon', '.woff2': 'font/woff2', '.webmanifest': 'application/manifest+json',
}

/** The built UI from `DIST`; the API goes on to the context's routes. */
async function serveDist(page: Page) {
  await page.route(`${ORIGIN}/**`, async route => {
    const { pathname } = new URL(route.request().url())
    if (pathname.startsWith('/api/')) return route.fallback()
    const file = join(DIST, pathname)
    if (pathname !== '/' && existsSync(file) && !file.endsWith('/'))
      return route.fulfill({ status: 200, contentType: TYPES[extname(file)] ?? 'application/octet-stream', body: readFileSync(file) })
    return route.fulfill({ status: 200, contentType: 'text/html', body: readFileSync(join(DIST, 'index.html')) })
  })
}

interface Probe {
  longtasks: [number, number][]
  /** The first page's answer. */
  tPage: number
  /** Two frames after the first row. */
  tRows: number
  nodesAtRows: number
  rowsAtFirst: number
}

/** Installed before the app: the long tasks, when the first page answered
 *  and when the first rows were painted. */
function probe() {
  const m: Probe = { longtasks: [], tPage: 0, tRows: 0, nodesAtRows: 0, rowsAtFirst: 0 }
  ;(window as unknown as { __m: Probe }).__m = m
  new PerformanceObserver(list => { for (const e of list.getEntries()) m.longtasks.push([e.startTime, e.duration]) }).observe({ type: 'longtask', buffered: true })
  const original = window.fetch
  window.fetch = async (...args: Parameters<typeof fetch>) => {
    const response = await original(...args)
    const url = String(args[0] instanceof Request ? args[0].url : args[0])
    if (!m.tPage && /\/api\/view\/sessions\/[^/?]+\?entries=/.test(url) && !url.includes('before=')) m.tPage = performance.now()
    return response
  }
  const tick = () => {
    const rows = document.querySelectorAll('.transcript .entry').length
    if (m.tPage && rows > 0) {
      requestAnimationFrame(() => requestAnimationFrame(() => {
        m.tRows = performance.now()
        m.nodesAtRows = document.getElementsByTagName('*').length
        m.rowsAtFirst = document.querySelectorAll('.transcript .entry').length
      }))
      return
    }
    requestAnimationFrame(tick)
  }
  requestAnimationFrame(tick)
}

const longest = (tasks: [number, number][], from: number, to: number) => {
  const during = tasks.filter(([start]) => start >= from && start <= to)
  return { count: during.length, longestMs: Math.max(0, ...during.map(([, d]) => d)), totalMs: during.reduce((a, [, d]) => a + d, 0) }
}

for (const profile of [
  { name: 'desktop', viewport: { width: 1280, height: 900 }, slowdown: 1 },
  { name: 'phone', viewport: { width: 390, height: 844 }, slowdown: 4 },
]) {
  for (let run = 1; run <= RUNS; run++) {
    test(`${profile.name}, run ${run}${BASELINE ? ' (baseline, pages on demand)' : ''}`, async ({ browser }) => {
      const context = await browser.newContext({ baseURL: ORIGIN, viewport: profile.viewport })
      const page = await context.newPage()
      const unanswered: string[] = []
      page.on('response', response => { if (response.status() === 404 && response.url().includes('/api/')) unanswered.push(new URL(response.url()).pathname) })
      const fixture = await routeHistory(context, { entries: ENTRIES, ended: true, longOutput: LONG_OUTPUT })
      await serveDist(page)
      try {
        if (profile.slowdown > 1) {
          const cdp = await context.newCDPSession(page)
          await cdp.send('Emulation.setCPUThrottlingRate', { rate: profile.slowdown })
        }
        await page.addInitScript(probe)
        const t0 = Date.now()
        await page.goto(`${ORIGIN}/sessions/long`)
        await page.waitForFunction(() => (window as unknown as { __m: Probe }).__m.tRows > 0, undefined, { timeout: 120_000, polling: 50 })
        const first = await page.evaluate(() => {
          const m = (window as unknown as { __m: Probe }).__m
          return { tPage: m.tPage, tRows: m.tRows, nodes: m.nodesAtRows, rows: m.rowsAtFirst, tasks: m.longtasks.slice() }
        })
        const rows = () => page.locator('.transcript .entry').count()
        // The pages after the first: by themselves, or on demand for the baseline.
        const wanted = 1 + PAGES
        if (BASELINE) {
          for (let i = 0; i < PAGES; i++) {
            const before = await rows()
            await page.locator('.history-head .load-older button').click()
            await expect.poll(rows, { timeout: 60_000 }).toBeGreaterThan(before)
          }
        }
        // The baseline's clicks may land near the top, where scrolling
        // loads more by itself: at least the pages, there.
        if (BASELINE) await expect.poll(() => fixture.pages.length, { timeout: 60_000 }).toBeGreaterThanOrEqual(wanted)
        else await expect.poll(() => fixture.pages.length, { timeout: 60_000 }).toBe(wanted)
        await expect.poll(rows, { timeout: 60_000 }).toBeGreaterThan(first.rows + 150)
        await page.evaluate(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))))
        const after = await page.evaluate(() => {
          const m = (window as unknown as { __m: Probe }).__m
          const el = document.querySelector<HTMLElement>('.transcript')!
          return {
            t: performance.now(), tasks: m.longtasks.slice(),
            nodes: document.getElementsByTagName('*').length,
            rows: document.querySelectorAll('.transcript .entry').length,
            endGap: el.scrollHeight - el.scrollTop - el.clientHeight,
            heapMB: ((performance as unknown as { memory?: { usedJSHeapSize: number } }).memory?.usedJSHeapSize ?? 0) / 2 ** 20,
          }
        })
        // A moment for anything that would still come (nothing should).
        await page.waitForTimeout(1500)
        if (!BASELINE) expect(fixture.pages.length).toBe(wanted)
        // Scrolling up through the loaded rows afterwards.
        const scroll = await page.evaluate(async ({ frames, step }) => {
          const frame = () => new Promise<number>(r => requestAnimationFrame(r))
          const el = document.querySelector<HTMLElement>('.transcript')!
          const gaps: number[] = []
          let last = await frame()
          for (let i = 0; i < frames; i++) {
            el.scrollTop -= step
            const now = await frame()
            gaps.push(now - last)
            last = now
          }
          gaps.sort((a, b) => a - b)
          return { meanMs: gaps.reduce((a, b) => a + b, 0) / gaps.length, p95Ms: gaps[Math.floor(gaps.length * 0.95)], maxMs: gaps[gaps.length - 1] }
        }, { frames: SCROLL_FRAMES, step: SCROLL_STEP })
        const during = longest(after.tasks, first.tRows, after.t)
        const row = {
          build: BASELINE ? 'before' : 'after', profile: profile.name, run, load1: loadavg()[0], wallMs: Date.now() - t0,
          firstRows: { navToRowsMs: Math.round(first.tRows), pageToRowsMs: Math.round(first.tRows - first.tPage), rows: first.rows, nodes: first.nodes, ...longest(first.tasks, 0, first.tRows) },
          pages: { ms: Math.round(after.t - first.tRows), ...during, rows: after.rows, nodes: after.nodes, endGap: Math.round(after.endGap), heapMB: Math.round(after.heapMB) },
          scroll: { meanMs: +scroll.meanMs.toFixed(1), p95Ms: +scroll.p95Ms.toFixed(1), maxMs: +scroll.maxMs.toFixed(1) },
        }
        console.log(`PREFETCH ${JSON.stringify(row)}`)
        test.info().annotations.push({ type: 'prefetch', description: JSON.stringify(row) })
        expect(unanswered).toEqual([])
      } finally {
        await fixture.release()
        await context.close()
      }
    })
  }
}
