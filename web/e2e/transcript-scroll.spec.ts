// The transcript's scrolling box (Session's `Scroller`) against a synthetic
// turn of one page of entries (nothing older to read in the background,
// so nothing moves but what each test does): it follows the end while the reader is there, also
// when the box below it changes (the composer grows as the operator types,
// or shrinks in the very frame a new entry arrives); away from the end, new
// entries leave the view where it is and count in the "Latest" pill.
import { expect, test, type Page } from '@playwright/test'
import { startCollector, type Collector } from './collector'
import { entry, routeHistory, type HistoryFixture } from './history-fixtures'

const ENTRIES = 100

let collector: Collector
test.beforeAll(async () => { collector = await startCollector() })
test.afterAll(async () => { await collector?.stop() })

/** The session `long` at its end, with the item stream held for `push`. */
async function open(page: Page, fixture: HistoryFixture) {
  await page.goto(`${collector.origin}/sessions/long`)
  await expect(page.locator('.entry').last()).toBeInViewport()
  // The stream is held: pushed entries arrive on it.
  await expect.poll(() => fixture.streamHeld()).toBe(true)
}

/** `n` entries after the turn's last. */
const next = (n: number) => Array.from({ length: n }, (_, i) => entry(ENTRIES + 1 + i))

/** The transcript's scroll position once the frame after the last change
 *  has passed (its scroll event seen, its observers run). Read once after
 *  it: a retried reading would let a later render hide what a frame did. */
const settled = (page: Page) => page.locator('.transcript').evaluate(el => new Promise<number>(done => requestAnimationFrame(() => requestAnimationFrame(() => done(el.scrollTop)))))

/** How far the view stands above the end of the transcript, in pixels. */
const aboveEnd = (page: Page) => page.locator('.transcript').evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight)

/** The last of `n` pushed entries is shown. */
const pushed = (page: Page, n: number) => expect(page.locator(`.entry[data-item-id="${(ENTRIES + n) % 2 === 0 ? 'call' : 'msg'}-${ENTRIES + n}"]`)).toHaveCount(1)

test('follows the end when a new entry arrives', async ({ context, page }) => {
  const fixture = await routeHistory(context, { entries: ENTRIES })
  try {
    await open(page, fixture)
    await fixture.push(next(3))
    await pushed(page, 3)
    await settled(page)
    expect(await aboveEnd(page), 'pixels above the end').toBeLessThan(2)
    await expect(page.getByRole('button', { name: /^Latest/ })).toHaveCount(0)
  } finally { await fixture.release() }
})

test('away from the end, a new entry leaves the view where it is and counts in the pill', async ({ context, page }) => {
  const fixture = await routeHistory(context, { entries: ENTRIES })
  try {
    await open(page, fixture)
    const transcript = page.locator('.transcript')
    await transcript.evaluate(el => { el.scrollTop -= 900 })
    const before = await settled(page)
    await fixture.push(next(3))
    await pushed(page, 3)
    const pill = page.getByRole('button', { name: /^Latest/ })
    await expect(pill).toContainText('3 new entries')
    expect(await transcript.evaluate(el => el.scrollTop)).toBe(before)
    await pill.click()
    await expect(pill).toHaveCount(0)
    await expect.poll(() => aboveEnd(page)).toBeLessThan(2)
  } finally { await fixture.release() }
})

test('keeps the end while the composer grows as the operator types', async ({ context, page }) => {
  // A turn of three pages: the two older ones are read in the background
  // first, so that nothing but the typing moves the view.
  const fixture = await routeHistory(context, { entries: 3 * ENTRIES })
  try {
    await open(page, fixture)
    await expect.poll(() => fixture.pages.length, { timeout: 15_000 }).toBe(3)
    const box = page.locator('.composer textarea')
    const was = (await box.boundingBox())!.height
    await box.fill(Array.from({ length: 8 }, (_, i) => `line ${i + 1}`).join('\n'))
    await expect.poll(async () => (await box.boundingBox())!.height).toBeGreaterThan(was + 60)
    await settled(page)
    expect(await aboveEnd(page), 'pixels above the end').toBeLessThan(2)
  } finally { await fixture.release() }
})

test('keeps the end when the composer shrinks in the frame a new entry arrives', async ({ context, page }) => {
  // The browser clamps the scroll position when the box grows, and tells
  // of it a frame later; a render that adds rows meanwhile must still find
  // the reader at the end.
  await context.addInitScript(() => {
    const read = ReadableStreamDefaultReader.prototype.read
    ReadableStreamDefaultReader.prototype.read = async function (this: ReadableStreamDefaultReader<Uint8Array>) {
      const result = await read.call(this)
      const hook = (window as unknown as { __onChunk?: (text: string) => void }).__onChunk
      if (hook && result.value) hook(new TextDecoder().decode(result.value, { stream: true }))
      return result
    } as typeof read
  })
  const fixture = await routeHistory(context, { entries: ENTRIES })
  try {
    await open(page, fixture)
    const box = page.locator('.composer textarea')
    await box.fill(Array.from({ length: 8 }, (_, i) => `line ${i + 1}`).join('\n'))
    await expect.poll(async () => (await box.boundingBox())!.height).toBeGreaterThan(100)
    await expect(page.locator('.entry').last()).toBeInViewport()
    // In the task that brings the entries, just before they are applied:
    // the draft is cleared (the composer shrinks, the transcript grows, its
    // scroll position is clamped at once).
    await page.evaluate(() => {
      (window as unknown as { __onChunk?: (text: string) => void }).__onChunk = (text) => {
        if (!text.includes('event: item')) return
        delete (window as unknown as { __onChunk?: unknown }).__onChunk
        const ta = document.querySelector<HTMLTextAreaElement>('.composer textarea')!
        Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(ta, '')
        ta.dispatchEvent(new Event('input', { bubbles: true }))
        void document.querySelector<HTMLElement>('.transcript')!.scrollTop
      }
    })
    await fixture.push(next(3))
    await pushed(page, 3)
    await expect(box).toHaveValue('')
    await settled(page)
    expect(await aboveEnd(page), 'pixels above the end').toBeLessThan(2)
    await expect(page.getByRole('button', { name: /^Latest/ })).toHaveCount(0)
  } finally { await fixture.release() }
})
