// UI R4: real host settings previews, persistent defaults and the first-prompt gate.
import { expect, test, type Page, type APIRequestContext } from '@playwright/test'
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { startCollector, type Collector } from './collector'
import { defaultHostDir, fakeAgent, testHost, type TestHost } from './host'

const PASSWORD = 'correct horse battery staple'
const select = (id: string, current: string, values: string[]) => ({ id, category: id === 'effort' ? 'thought_level' : id, name: id === 'mode' ? 'Permission' : id[0].toUpperCase() + id.slice(1), type: 'select', currentValue: current, options: values.map(value => ({ value, name: value })) })
const options = [select('model', 'opus', ['opus', 'sonnet']), select('mode', 'default', ['default', 'bypass']), select('effort', 'low', ['low', 'high']), { id: 'fast', name: 'Fast', type: 'boolean', currentValue: false }]
const artifact = join(process.cwd(), '../.superpowers/sdd/ui-r4/screenshots')
async function setup(page: Page, collector: Collector) {
  await page.goto(collector.setupLink)
  await page.getByLabel('Password', { exact: true }).fill(PASSWORD)
  await page.getByLabel('Password again', { exact: true }).fill(PASSWORD)
  await page.getByRole('button', { name: 'Set up', exact: true }).click()
  await page.getByRole('button', { name: 'Skip for now', exact: true }).click()
  await expect(page).toHaveURL(`${collector.origin}/sessions`)
}

for (const width of [390, 1280]) for (const appearance of ['light', 'dark'] as const) {
  test(`browse directory selection at ${width}px ${appearance}`, async ({ browser }) => {
    const collector = await startCollector()
    const host = testHost(fakeAgent('claude', { config_options: options, chunks: ['Ready.'] }))
    const context = await browser.newContext({ baseURL: collector.origin, viewport: { width, height: width < 768 ? 844 : 900 }, reducedMotion: 'reduce', colorScheme: appearance })
    const page = await context.newPage()
    try {
      await setup(page, collector)
      const hostId = await pair(context.request, collector, host, 'Browse host')
      const project = join(realpathSync(host.dir), 'synthetic-project')
      const workspace = join(project, 'workspace'), nested = join(workspace, 'nested')
      mkdirSync(nested, { recursive: true })
      for (let i = 0; i < 40; i++) mkdirSync(join(workspace, `directory-${String(i).padStart(2, '0')}`))
      await page.goto(`/new?${new URLSearchParams({ host: hostId, cwd: project })}`)
      const form = page.getByRole('form', { name: 'New session', exact: true })
      const field = form.getByRole('combobox', { name: /^Project/ })
      const browse = form.getByRole('group', { name: 'Browse directories', exact: true })
      const use = browse.getByRole('button', { name: 'Use this directory', exact: true })
      const starts: object[] = []
      page.on('request', request => { if (request.method() === 'POST' && request.url().endsWith('/api/sessions')) starts.push(request.postDataJSON()) })
      await form.getByRole('button', { name: 'Browse', exact: true }).click()
      // A focused row keeps native Enter activation and descends.
      await browse.getByRole('button', { name: 'workspace', exact: true }).press('Enter')
      await expect(browse.getByText(workspace, { exact: true })).toBeVisible()
      // The path is also shown while loading; wait for the actual listing.
      await expect(use).toBeVisible()
      await expect(use).toBeFocused()
      await expect(use).toHaveAccessibleDescription(workspace)
      await expect(browse.locator('.picker-path')).toHaveCSS('white-space', 'nowrap')
      expect(await browse.evaluate(element => element.scrollHeight > element.clientHeight && element.scrollTop === 0)).toBe(true)
      await expect(use).toBeInViewport({ ratio: 1 })
      if (width < 768) expect((await use.boundingBox())!.height).toBeGreaterThanOrEqual(44)
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
      if (process.env.PICKER_SCREENSHOTS === '1') {
        const directory = join(process.cwd(), '../.superpowers/sdd/picker-choose/screenshots')
        mkdirSync(directory, { recursive: true })
        await page.evaluate(async () => { await document.fonts.ready })
        await page.screenshot({ path: join(directory, `browse-${width}-${appearance}.png`), fullPage: true, animations: 'disabled' })
      }
      await browse.evaluate(element => { element.scrollTop = element.scrollHeight })
      await expect(use).toBeInViewport({ ratio: 1 })
      await page.keyboard.down('Enter')
      await expect(field).toHaveValue(workspace)
      await expect(browse).toHaveCount(0)
      await expect(field).toBeFocused()
      await expect(form.getByRole('button', { name: 'Start session', exact: true })).toBeEnabled()
      await page.keyboard.down('Enter')
      await page.keyboard.up('Enter')
      expect(starts).toHaveLength(0)
      await expect(form).toBeVisible()
      await form.getByRole('button', { name: 'Browse', exact: true }).click()
      await browse.getByRole('button', { name: 'nested', exact: true }).click()
      await expect(browse.getByText(nested, { exact: true })).toBeVisible()
      // Start in the browser goes only under the hat shown for the field's
      // folder: the folder chosen here must resolve before the next Start.
      const resolvedNested = page.waitForResponse(response => response.url().endsWith('/api/hats/resolve') && response.request().postDataJSON().path === nested)
      await form.getByRole('textbox', { name: /^First message/ }).click()
      await expect(field).toHaveValue(nested)
      await expect(browse).toHaveCount(0)
      await resolvedNested
      await form.getByRole('button', { name: 'Browse', exact: true }).click()
      await expect(use).toBeVisible()
      await field.press('Escape')
      await expect(browse).toHaveCount(0)
      await expect(form).toBeVisible()
      await expect(field).toHaveValue(nested)
      const launch = join(nested, 'launch-target')
      mkdirSync(launch)
      await form.getByRole('button', { name: 'Browse', exact: true }).click()
      await browse.getByRole('button', { name: 'launch-target', exact: true }).click()
      await expect(use).toHaveAccessibleDescription(launch)
      let release = () => {}
      const held = new Promise<void>(resolve => { release = resolve })
      await page.route('**/api/hats/resolve', async route => {
        if (route.request().postDataJSON().path === launch) await held
        await route.continue()
      })
      const startBox = (await form.getByRole('button', { name: 'Start session', exact: true }).boundingBox())!
      try {
        if (appearance === 'dark') {
          const shortcut = width === 1280 ? 'Meta+Enter' : 'Control+Enter'
          await page.keyboard.press(shortcut)
          await page.keyboard.press(shortcut)
        } else await form.getByRole('button', { name: 'Start session', exact: true }).dblclick()
        await expect(form.getByText('Preparing session…', { exact: true })).toBeVisible()
        expect((await form.getByRole('button', { name: 'Start session', exact: true }).boundingBox())!.y).toBeCloseTo(startBox.y, 0)
        expect(starts).toHaveLength(0)
        const start = form.getByRole('button', { name: 'Start session', exact: true })
        // Rotation or browser chrome can reduce the viewport during resolution.
        await page.setViewportSize({ width, height: 460 })
        await expect(start).toBeInViewport({ ratio: 1 })
        await expect(start).toHaveAttribute('aria-busy', 'true')
        await expect(start).toBeEnabled()
        await expect(start).toHaveCSS('opacity', '0.6')
      } finally { release() }
      await expect(page).toHaveURL(/\/sessions\/[^/?]+$/, { timeout: 45_000 })
      expect(starts).toHaveLength(1)
      expect(starts[0]).toMatchObject({ cwd: launch })
    } finally { await context.close(); await host.stop(); await collector.stop() }
  })
}

test('touch scrolling outside the picker does not choose; tapping and Start do', async ({ browser }) => {
  const collector = await startCollector(), host = testHost(fakeAgent('claude', { config_options: options, chunks: ['Ready.'] }))
  const context = await browser.newContext({ baseURL: collector.origin, viewport: { width: 390, height: 600 }, hasTouch: true, isMobile: true, reducedMotion: 'reduce' })
  const page = await context.newPage()
  try {
    await setup(page, collector)
    const hostId = await pair(context.request, collector, host, 'Touch host')
    const project = join(realpathSync(host.dir), 'synthetic-project'), child = join(project, 'child'), nested = join(child, 'nested')
    mkdirSync(nested, { recursive: true })
    await page.goto(`/new?${new URLSearchParams({ host: hostId, cwd: project })}`)
    const form = page.getByRole('form', { name: 'New session', exact: true }), field = form.getByRole('combobox', { name: /^Project/ })
    const browse = form.getByRole('group', { name: 'Browse directories', exact: true })
    await form.getByRole('button', { name: 'Browse', exact: true }).tap()
    await browse.getByRole('button', { name: 'child', exact: true }).tap()
    await expect(browse.getByRole('button', { name: 'Use this directory', exact: true })).toHaveAccessibleDescription(child)
    const body = page.locator('.ns-scrim')
    await expect.poll(() => body.evaluate(element => element.scrollHeight > element.clientHeight)).toBe(true)
    await body.evaluate(element => { element.scrollTop = 0 })
    const box = (await body.boundingBox())!, x = box.x + 2, y = box.y + box.height - 10
    const touch = await context.newCDPSession(page)
    await touch.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] })
    for (const delta of [40, 80, 120, 160]) await touch.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x, y: y - delta }] })
    await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] })
    await expect.poll(() => body.evaluate(element => element.scrollTop)).toBeGreaterThan(0)
    await expect(browse).toBeVisible()
    await expect(field).toHaveValue(project)
    const prompt = form.getByRole('textbox', { name: /^First message/ })
    // Start in the browser goes only under the hat shown for the field's
    // folder: the folder chosen by the tap must resolve before it.
    const resolvedChild = page.waitForResponse(response => response.url().endsWith('/api/hats/resolve') && response.request().postDataJSON().path === child)
    await prompt.tap()
    await expect(prompt).toBeFocused()
    await expect(field).toHaveValue(child)
    await expect(browse).toHaveCount(0)
    await resolvedChild
    await form.getByRole('button', { name: 'Browse', exact: true }).tap()
    await browse.getByRole('button', { name: 'nested', exact: true }).tap()
    await expect(browse.getByRole('button', { name: 'Use this directory', exact: true })).toHaveAccessibleDescription(nested)
    const started = page.waitForRequest(request => request.method() === 'POST' && request.url().endsWith('/api/sessions'))
    await form.getByRole('button', { name: 'Start session', exact: true }).tap()
    expect((await started).postDataJSON()).toMatchObject({ cwd: nested })
    await expect(page).toHaveURL(/\/sessions\/[^/?]+$/, { timeout: 45_000 })
  } finally { await context.close(); await host.stop(); await collector.stop() }
})
async function pair(request: APIRequestContext, collector: Collector, host: TestHost, name: string) {
  const code = await (await request.post(`${collector.origin}/api/hosts/pairing-codes`, { headers: { origin: collector.origin } })).json()
  expect(await host.join(`hennery host join ${collector.origin} ${code.code}`, ['--name', name, '--no-runtime'])).toBe(0)
  const configPath = join(defaultHostDir(host.dir), 'host.toml')
  const config = readFileSync(configPath, 'utf8')
  writeFileSync(configPath, `workspace_roots = [${JSON.stringify(realpathSync(host.dir))}]\n${config}`)
  host.run()
  let id = ''
  await expect(async () => {
    const hosts = await (await request.get(`${collector.origin}/api/hosts`)).json()
    const found = hosts.find((h: { name: string; connected: boolean }) => h.name === name && h.connected)
    expect(found).toBeTruthy()
    id = found.host_id
  }).toPass({ timeout: 30_000 })
  return id
}
async function capture(page: Page, name: string) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
  if (process.env.UI_R4_SCREENSHOTS !== '1') return
  mkdirSync(artifact, { recursive: true })
  await page.evaluate(async () => { await document.fonts.ready })
  await page.screenshot({ path: join(artifact, `${name}.png`), fullPage: true, animations: 'disabled' })
}
for (const width of [390, 1280]) for (const appearance of ['light', 'dark'] as const) {
  test(`defaults and reviewed Sonnet launch at ${width}px ${appearance}`, async ({ browser }) => {
    test.setTimeout(120_000)
    const collector = await startCollector(), scratch = mkdtempSync(join(tmpdir(), 'hennery-r4-log-'))
    const log = join(scratch, 'config.log')
    const host = testHost(fakeAgent('claude', { config_options: options, model_switch_drops_option: 'fast', config_log: log, chunks: ['Ready to work.'] }))
    const second = testHost(fakeAgent('claude', { config_options: [select('model', 'other', ['other']), select('mode', 'default', ['default']), select('effort', 'low', ['low'])], chunks: ['Other host.'] }))
    const context = await browser.newContext({ baseURL: collector.origin, viewport: { width, height: width < 768 ? 844 : 900 }, reducedMotion: 'reduce', colorScheme: appearance })
    const page = await context.newPage()
    const starts: object[] = [], prompts: string[] = [], wire: string[] = []
    let releaseStart = () => {}
    page.on('request', request => { wire.push(`${request.method()} ${new URL(request.url()).pathname}${new URL(request.url()).search}`); if (request.method() === 'POST' && request.url().endsWith('/api/sessions')) starts.push(request.postDataJSON()); if (/\/prompt$/.test(request.url()) && request.method() === 'POST') prompts.push(request.url()) })
    try {
      await setup(page, collector)
      const hostId = await pair(context.request, collector, host, 'Catalog host')
      const secondId = await pair(context.request, collector, second, 'Other catalog host')
      const project = join(realpathSync(host.dir), 'synthetic-project'), secondProject = join(realpathSync(second.dir), 'synthetic-project')
      mkdirSync(project); mkdirSync(secondProject)
      const hats = await (await context.request.get('/api/hats')).json(), hat = hats[0]
      const catalogPath = `/api/hosts/${hostId}/runtime-catalog?${new URLSearchParams({ agent: 'claude', cwd: project })}`
      expect(await (await context.request.get(catalogPath)).json()).toMatchObject({ freshness: 'unknown' })
      const probe = await context.request.post(catalogPath, { headers: { origin: collector.origin } })
      expect(await probe.json()).toMatchObject({ freshness: 'fresh' })
      expect(await (await context.request.get(catalogPath)).json()).toMatchObject({ freshness: 'cached', saved_at: expect.any(Number) })
      expect((await context.request.post(`/api/hosts/${secondId}/runtime-catalog?${new URLSearchParams({ agent: 'claude', cwd: secondProject })}`, { headers: { origin: collector.origin } })).ok()).toBe(true)
      const defaultsProbe = await context.request.get(`/api/hats/${hat.id}/session-defaults?agent=claude`)
      expect(defaultsProbe.ok()).toBe(true)
      // The old Defaults address lands on the agent page, on the hat's tab.
      await page.goto(`/settings/defaults?${new URLSearchParams({ host: hostId, cwd: project, agent: 'claude', hat: hat.id })}`)
      await expect(page).toHaveURL(`/settings/agents/claude?hat=${hat.id}`)
      const editor = page.getByRole('region', { name: `Claude in ${hat.name}`, exact: true })
      // Both hosts are read in their home folders: the model row offers every model either host has.
      await expect(editor.getByLabel('Model', { exact: true })).toBeEnabled()
      await expect(page.getByRole('table', { name: 'What each host uses', exact: true }).or(page.getByRole('table', { name: 'Result per host', exact: true }))).toBeVisible()
      for (const model of ['sonnet', 'other']) await expect(editor.getByLabel('Model', { exact: true }).getByRole('option', { name: model, exact: true })).toHaveCount(1)
      await capture(page, `defaults-context-${width}-${appearance}`)
      await editor.getByLabel('Model', { exact: true }).selectOption('sonnet')
      await editor.getByLabel('Effort', { exact: true }).selectOption('high')
      await expect(editor.getByText('Set here', { exact: true })).toHaveCount(2)
      // The other host offers neither: the page says so before the save.
      await expect(editor.getByText(/^Not offered on Other catalog host any more\./)).toHaveCount(2)
      if (width < 768) await editor.scrollIntoViewIfNeeded()
      await capture(page, `defaults-${width}-${appearance}`)
      await editor.getByRole('button', { name: 'Save', exact: true }).click()
      await expect(editor.getByRole('status')).toHaveText(`Saved. New Claude sessions in ${hat.name} get it.`)
      await capture(page, `defaults-saved-${width}-${appearance}`)
      await page.reload()
      await expect(editor.getByLabel('Model', { exact: true })).toHaveValue('sonnet')
      await expect(editor.getByText('Set here', { exact: true })).toHaveCount(2)
      await page.goto(`/new?${new URLSearchParams({ host: secondId, cwd: secondProject })}`)
      await page.getByRole('button', { name: 'Session settings', exact: true }).click()
      await expect(page.getByRole('status').filter({ hasText: /^Saved Model/ })).toHaveText('Saved Model “sonnet” is unavailable on this host; using other.')
      await expect(page.getByRole('status').filter({ hasText: /^Saved Effort/ })).toHaveText('Saved Effort “high” is unavailable on this host; using low.')
      await page.getByRole('button', { name: 'Close session settings', exact: true }).click()
      await expect(page.getByRole('status').filter({ hasText: /^Saved Model/ })).toBeVisible()
      await page.getByRole('button', { name: 'Start session', exact: true }).click()
      await expect(page).toHaveURL(/\/sessions\/[^/?]+$/, { timeout: 45_000 })
      expect(starts.at(-1)).toEqual({ host_id: secondId, agent: 'claude', cwd: secondProject, model: 'other', mode: 'default', axes: { effort: 'low' } })
      const unavailableCatalog = /\/api\/hosts\/[^/]+\/runtime-catalog\?/
      await page.route(unavailableCatalog, route => route.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ code: 'catalog_unavailable', message: 'The settings preview is unavailable.' }) }))
      await page.goto(`/new?${new URLSearchParams({ host: hostId, cwd: project })}`)
      const form = page.getByRole('form', { name: 'New session', exact: true })
      await form.getByRole('button', { name: 'Session settings', exact: true }).click()
      await expect(form.getByRole('button', { name: 'Start session', exact: true })).toBeEnabled()
      await expect(page.getByText('Agent defaults are unknown. Hat overrides and your choices will still be requested and checked after starting.', { exact: true })).toBeVisible()
      await capture(page, `launcher-unavailable-${width}-${appearance}`)
      await page.unroute(unavailableCatalog)
      await page.reload()
      await form.getByRole('textbox', { name: /^First message/ }).fill('Prepare synthetic notes.')
      const autocomplete = form.getByRole('combobox', { name: /^Project/ })
      const browsed = page.waitForResponse(response => new URL(response.url()).pathname.endsWith('/browse') && new URL(response.url()).searchParams.get('path') === realpathSync(host.dir))
      await autocomplete.fill(join(realpathSync(host.dir), 'synthetic-pro'))
      expect((await browsed).status()).toBe(200)
      await expect(form.getByRole('option', { name: 'synthetic-project', exact: true })).toBeVisible()
      await capture(page, `launcher-autocomplete-${width}-${appearance}`)
      await autocomplete.press('ArrowDown'); await autocomplete.press('Enter')
      await expect(autocomplete).toHaveValue(project)
      await expect(form.getByRole('button', { name: 'Start session', exact: true })).toBeEnabled()
      await capture(page, `launcher-${width}-${appearance}`)
      await expect(form.getByRole('button', { name: 'Session settings', exact: true })).toHaveAttribute('aria-expanded', 'false')
      await form.getByRole('button', { name: 'Session settings', exact: true }).click()
      await capture(page, `launcher-config-${width}-${appearance}`)
      await page.getByRole('button', { name: 'Close session settings', exact: true }).click()
      await form.getByRole('link', { name: 'Edit defaults', exact: true }).click()
      await page.getByRole('link', { name: 'Back to new session', exact: true }).click()
      await expect(form.getByRole('textbox', { name: /^First message/ })).toHaveValue('Prepare synthetic notes.')
      await expect(form.getByRole('button', { name: 'Start session', exact: true })).toBeEnabled()
      const heldStart = new Promise<void>(resolve => { releaseStart = resolve })
      await page.route('**/api/sessions', async route => { if (route.request().method() === 'POST') await heldStart; await route.continue() })
      await form.getByRole('button', { name: 'Start session', exact: true }).click()
      const close = page.getByRole('button', { name: 'Close new session', exact: true })
      await expect(page.getByRole('dialog', { name: 'New session', exact: true })).toBeFocused()
      await expect(form.locator('.ns-fields')).toHaveAttribute('inert', '')
      await page.keyboard.press('Tab'); await expect(close).toBeFocused()
      await page.keyboard.press('Shift+Tab'); await expect(close).toBeFocused()
      await capture(page, `launcher-starting-${width}-${appearance}`)
      releaseStart()
      await expect(page).toHaveURL(/\/sessions\/[^/?]+$/, { timeout: 45_000 })
      await expect(page.locator('.bubble.user')).toHaveText('Prepare synthetic notes.')
      await expect(page.getByRole('heading', { name: 'Prepare synthetic notes.', exact: true, level: 1 }).locator('bdi')).toHaveClass('session-name-provisional')
      expect(starts.at(-1)).toEqual({ host_id: hostId, agent: 'claude', cwd: project, model: 'sonnet', mode: 'default', axes: { effort: 'high' } })
      expect(prompts).toHaveLength(1)
      const firstPrompt = wire.findIndex(path => path.startsWith('POST ') && path.endsWith('/prompt'))
      expect(wire.slice(0, firstPrompt).some(path => /^GET \/api\/sessions\/[^/]+\/catalog$/.test(path))).toBe(true)
      expect(wire.slice(0, firstPrompt).some(path => /^GET \/api\/view\/sessions\/[^?]+\?limit=1$/.test(path))).toBe(true)
      expect(readFileSync(log, 'utf8')).toBe('model=sonnet\neffort=high\n')
      expect(readFileSync(log, 'utf8')).not.toContain('fast=')
      // The latest saved Sonnet catalog proves fast is unavailable. Fall back
      // visibly without erasing the stored nonsecurity override.
      const saved = await (await context.request.get(`/api/hats/${hat.id}/session-defaults?agent=claude`)).json()
      expect((await context.request.put(`/api/hats/${hat.id}/session-defaults?agent=claude`, { headers: { origin: collector.origin }, data: { revision: saved.revision, config: { model: 'sonnet', axes: { fast: false } } } })).ok()).toBe(true)
      await page.goto(`/new?${new URLSearchParams({ host: hostId, cwd: project })}`)
      const projectField = form.getByRole('combobox', { name: /^Project/ })
      await projectField.fill('synthetic-project')
      const recent = form.getByRole('listbox').getByRole('option', { name: /^synthetic-project\b/ })
      await expect(recent.locator('time')).toHaveAttribute('datetime', /^\d{4}-\d{2}-\d{2}T/)
      await recent.scrollIntoViewIfNeeded()
      await capture(page, `launcher-recents-${width}-${appearance}`)
      await recent.click()
      await form.getByRole('textbox', { name: /^First message/ }).fill('Use the visible fallback.')
      await expect(form.getByRole('button', { name: 'Start session', exact: true })).toBeEnabled()
      await expect(page.getByRole('status').filter({ hasText: /^Saved fast/ })).toHaveText('Saved fast “false” is unavailable on this host; using agent default.')
      await form.getByRole('button', { name: 'Start session', exact: true }).click()
      await expect(page).toHaveURL(/\/sessions\/[^/?]+$/, { timeout: 45_000 })
      expect(starts.at(-1)).toEqual({ host_id: hostId, agent: 'claude', cwd: project, model: 'sonnet', mode: 'default' })
      expect(prompts).toHaveLength(2)
      await expect(page.locator('.bubble.user')).toHaveText('Use the visible fallback.')
      // With no preview, the override must first be attempted. A real refusal
      // offers a deliberate retry that omits only fast and preserves the draft.
      let previewReads = 0
      await page.route(unavailableCatalog, route => ++previewReads === 1 ? route.fulfill({ status: 409, contentType: 'application/json', body: JSON.stringify({ code: 'catalog_unavailable', message: 'No saved preview' }) }) : route.continue())
      await page.goto(`/new?${new URLSearchParams({ host: hostId, cwd: project })}`)
      await form.getByRole('textbox', { name: /^First message/ }).fill('Retain this draft.')
      await expect(form.getByRole('button', { name: 'Start session', exact: true })).toBeEnabled()
      await form.getByRole('button', { name: 'Start session', exact: true }).click()
      await expect(page.getByRole('alert')).toContainText('The requested session settings could not be confirmed.')
      expect(starts.at(-1)).toEqual({ host_id: hostId, agent: 'claude', cwd: project, model: 'sonnet', axes: { fast: false } })
      expect(prompts).toHaveLength(2)
      const review = page.getByRole('link', { name: 'Review started session', exact: true })
      await expect(review).toBeVisible()
      const sessionId = new URL((await review.getAttribute('href'))!, collector.origin).pathname.split('/').at(-1)!
      expect(await page.evaluate(id => sessionStorage.getItem(`hennery.draft.${id}`), sessionId)).toBe('Retain this draft.')
      await capture(page, `launcher-review-${width}-${appearance}`)
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
      await page.getByRole('button', { name: 'Start with agent default for fast', exact: true }).click()
      await expect(page).toHaveURL(/\/sessions\/[^/?]+$/, { timeout: 45_000 })
      expect(starts.at(-1)).toEqual({ host_id: hostId, agent: 'claude', cwd: project, model: 'sonnet' })
      expect(prompts).toHaveLength(3)
      expect(prompts.every(url => !url.endsWith(`/sessions/${sessionId}/prompt`))).toBe(true)
      await expect(page.locator('.bubble.user')).toHaveText('Retain this draft.')
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
      // A cached catalog cannot soften a security requirement. The unavailable
      // saved mode must reach the adapter and hold the first prompt visibly.
      const beforeSecurity = await (await context.request.get(`/api/hats/${hat.id}/session-defaults?agent=claude`)).json()
      expect((await context.request.put(`/api/hats/${hat.id}/session-defaults?agent=claude`, { headers: { origin: collector.origin }, data: { revision: beforeSecurity.revision, config: { mode: 'unavailable-safe-mode' } } })).ok()).toBe(true)
      await page.goto(`/new?${new URLSearchParams({ host: secondId, cwd: secondProject })}`)
      await form.getByRole('textbox', { name: /^First message/ }).fill('Keep the security requirement.')
      await expect(page.getByRole('status').filter({ hasText: /^Saved Permission/ })).toHaveText('Saved Permission “unavailable-safe-mode” is unavailable on this host; it will still be requested and must be confirmed before the first prompt.')
      await form.getByRole('button', { name: 'Start session', exact: true }).click()
      await expect(page).toHaveURL(/\/sessions\/[^/?]+$/, { timeout: 45_000 })
      expect(starts.at(-1)).toMatchObject({ mode: 'unavailable-safe-mode' })
      expect(prompts).toHaveLength(3)
      await expect(page.getByRole('status').filter({ hasText: /^The requested session settings could not be confirmed/ })).toContainText('Permission: unavailable-safe-mode')
      await expect(page.getByRole('textbox', { name: 'Prompt', exact: true })).toHaveValue('Keep the security requirement.')
      await expect(page.getByRole('button', { name: /^Start with agent default/ })).toHaveCount(0)
      // Reset remains explicit and persistent.
      const current = await (await context.request.get(`/api/hats/${hat.id}/session-defaults?agent=claude`)).json()
      expect((await context.request.put(`/api/hats/${hat.id}/session-defaults?agent=claude`, { headers: { origin: collector.origin }, data: { revision: current.revision, config: {} } })).ok()).toBe(true)
      expect((await (await context.request.get(`/api/hats/${hat.id}/session-defaults?agent=claude`)).json()).config).toEqual({})
    } finally { releaseStart(); await context.close(); await host.stop(); await second.stop(); await collector.stop() }
  })
}
