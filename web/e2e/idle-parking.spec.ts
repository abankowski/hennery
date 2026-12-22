import { expect, test } from '@playwright/test'
import { startCollector } from './collector'

for (const width of [1280, 390]) test(`global parking settings round-trip at ${width}px`, async ({ browser }, testInfo) => {
  const collector = await startCollector()
  const context = await browser.newContext({ baseURL: collector.origin, viewport: { width, height: 900 } })
  try {
    const page = await context.newPage()
    expect((await page.request.post('/api/setup', {
      headers: { Origin: collector.origin },
      data: { token: new URL(collector.setupLink).hash.slice(1), password: 'correct horse battery staple', public_url: collector.origin },
    })).status()).toBe(201)
    await page.goto('/settings/limits')
    const card = page.getByRole('region', { name: 'Idle sessions', exact: true })
    const mode = card.getByRole('combobox', { name: 'Park idle sessions', exact: true })
    await expect(mode).toHaveValue('host')
    // The choice saves as it changes: no Save button.
    await mode.selectOption('3600')
    await expect(card.getByRole('status')).toHaveText('Parking settings saved.')
    await page.reload(); await expect(mode).toHaveValue('3600')
    await card.scrollIntoViewIfNeeded()
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    await card.screenshot({ path: testInfo.outputPath(`parking-${width}.png`) })
    // Custom minutes save on request, and come back as custom minutes.
    await mode.selectOption('custom')
    const minutes = card.getByRole('spinbutton', { name: 'Minutes idle before parking', exact: true })
    await minutes.fill('45')
    expect(await (await page.request.get('/api/settings/idle-parking')).json()).toEqual({ idle_timeout_secs: 3600 })
    await card.getByRole('button', { name: 'Save minutes', exact: true }).click()
    await expect(card.getByRole('status')).toHaveText('Parking settings saved.')
    expect(await (await page.request.get('/api/settings/idle-parking')).json()).toEqual({ idle_timeout_secs: 2700 })
    await page.reload(); await expect(mode).toHaveValue('custom'); await expect(minutes).toHaveValue('45')
    await mode.selectOption('0')
    await expect(card.getByRole('status')).toHaveText('Parking settings saved.')
    expect(await (await page.request.get('/api/settings/idle-parking')).json()).toEqual({ idle_timeout_secs: 0 })
    await page.reload(); await expect(mode).toHaveValue('0')
    await mode.selectOption('host')
    await expect(card.getByRole('status')).toHaveText('Parking settings saved.')
    expect(await (await page.request.get('/api/settings/idle-parking')).json()).toEqual({ idle_timeout_secs: null })
  } finally { await context.close(); await collector.stop() }
})
