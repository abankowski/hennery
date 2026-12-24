// Opt-in screenshots of the conversation history (redesign 2026-12 §5.1,
// boards History, HistoryOlder, HistoryLimit, HistoryLimitDark,
// HistoryPhone, HistoryStates) and the hat page's "Conversation history"
// (SettingsHatHistory): a long turn at rest with the strip and the button,
// older entries loading (the skeleton), the page that could not load, the
// limit card for a running and a finished turn, "Latest, N new entries",
// and the hat page with the limit on. Deterministic API fixtures
// (`history-fixtures.ts`); the real embedded bundle. Runs only with
// HENNERY_REDESIGN9_CAPTURES=<dir>.
import { expect, test, type Page } from '@playwright/test'
import { mkdir } from 'node:fs/promises'
import { resolve } from 'node:path'
import { startCollector, type Collector } from './collector'
import { entry, fonts, routeHistory, type HistoryOptions } from './history-fixtures'

const captures = process.env.HENNERY_REDESIGN9_CAPTURES
type Screen = 'history' | 'history-older' | 'history-error' | 'history-limit' | 'history-limit-finished' | 'history-latest' | 'settings-hat-history'
const SCREENS: Screen[] = ['history', 'history-older', 'history-error', 'history-limit', 'history-limit-finished', 'history-latest', 'settings-hat-history']

const OPTIONS: Record<Screen, HistoryOptions> = {
  history: { entries: 2410 },
  'history-older': { entries: 2410, older: 'hold' },
  'history-error': { entries: 2410, older: 'fail' },
  'history-limit': { entries: 4310, limit: 2000, serve: 1000 },
  'history-limit-finished': { entries: 4310, limit: 2000, ended: true, serve: 1000 },
  'history-latest': { entries: 2410 },
  'settings-hat-history': { entries: 2410, limit: 2000 },
}

/** Scroll the transcript so that its top is in view, and let what that
 *  loads settle. */
async function toTop(page: Page) {
  await page.locator('.transcript').evaluate(el => { el.scrollTop = 0 })
}

let collector: Collector
test.beforeAll(async () => { if (captures) collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

for (const [width, theme] of [[1280, 'light'], [1280, 'dark'], [390, 'light']] as const) for (const screen of SCREENS) test(`capture ${screen} ${width} ${theme}`, async ({ browser }) => {
  test.skip(!captures, 'Set HENNERY_REDESIGN9_CAPTURES to a directory')
  const context = await browser.newContext({ viewport: { width, height: width === 390 ? 844 : 900 }, colorScheme: theme, reducedMotion: 'reduce', timezoneId: 'UTC' })
  await context.addInitScript((value: string) => localStorage.setItem('hennery.hat', value), 'acme')
  const fixture = await routeHistory(context, OPTIONS[screen])
  try {
    const page = await context.newPage()
    if (screen === 'settings-hat-history') {
      await page.goto(`${collector.origin}/settings/hats/acme`)
      const group = page.getByRole('region', { name: 'Conversation history in Acme' })
      await expect(group.getByRole('switch', { name: 'Limit entries per turn' })).toBeChecked()
      await expect(group.getByRole('group', { name: 'Entries per turn' }).getByRole('button', { name: '2,000' })).toHaveAttribute('aria-pressed', 'true')
      await fonts(page)
      await mkdir(resolve(captures!), { recursive: true })
      if (width === 390) await group.scrollIntoViewIfNeeded()
      await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`) })
      return
    }
    await page.goto(`${collector.origin}/sessions/long`)
    const transcript = page.locator('.transcript')
    // Opened at the end: the newest entry in view, the strip naming the turn.
    await expect(page.locator('.entry').last()).toBeInViewport()
    await expect(page.locator('.turn-strip-button')).toContainText('Address the review comments on #854')
    if (screen === 'history') {
      // One older page in, the reader a little under the top: the button at rest.
      await toTop(page)
      await expect.poll(() => fixture.pages.length).toBe(2)
      await expect(page.getByRole('button', { name: 'Load older entries' })).toBeVisible()
      await transcript.evaluate(el => { el.scrollTop = 40 })
    } else if (screen === 'history-older') {
      await toTop(page)
      await expect(page.getByRole('status', { name: 'Loading older entries' })).toBeVisible()
      await expect(page.getByRole('button', { name: 'Loading…' })).toHaveAttribute('aria-busy', 'true')
    } else if (screen === 'history-error') {
      await toTop(page)
      await expect(page.getByRole('alert')).toContainText('Could not load older entries.')
      await expect(page.getByRole('button', { name: 'Try again' })).toBeVisible()
    } else if (screen === 'history-limit' || screen === 'history-limit-finished') {
      // Two thousand of a turn of 4,310 loaded (a thousand, then another
      // on scrolling up): the card stands in for the button.
      const card = page.getByRole('region', { name: 'History limit reached' })
      // The first thousand are held behind the window: each scroll to the
      // top shows 200 more of them, then the next page is asked for.
      await expect.poll(async () => { await toTop(page); return fixture.pages.length }, { timeout: 20_000 }).toBe(2)
      await expect.poll(async () => { await toTop(page); return card.count() }, { timeout: 20_000 }).toBe(1)
      await toTop(page)
      await expect(card).toContainText('Limit reached: 2,000 entries per turn in Acme')
      await expect(card).toContainText('2,310 older entries of this turn are saved but not loaded.')
      if (screen === 'history-limit') await expect(card).toContainText('The agent keeps working, and new entries still appear below.')
      else await expect(card).not.toContainText('The agent keeps working')
      await expect(page.getByRole('button', { name: 'Load older entries' })).toHaveCount(0)
      expect(fixture.pages).toEqual(['', 'c3311'])
    } else if (screen === 'history-latest') {
      await toTop(page)
      await expect.poll(() => fixture.pages.length).toBe(2)
      await transcript.evaluate(el => { el.scrollTop = 200 })
      const before = await transcript.evaluate(el => el.scrollTop)
      await fixture.push(Array.from({ length: 14 }, (_, i) => ({ ...entry(2411 + i), entry: undefined })))
      const pill = page.getByRole('button', { name: /^Latest/ })
      await expect(pill).toContainText('14 new entries')
      // The view did not move.
      expect(await transcript.evaluate(el => el.scrollTop)).toBe(before)
    }
    await fonts(page)
    await mkdir(resolve(captures!), { recursive: true })
    await page.screenshot({ path: resolve(captures!, `${screen}-${width}-${theme}.png`) })
  } finally {
    await fixture.release()
    await context.close()
  }
})
