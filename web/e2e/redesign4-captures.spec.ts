// Screens of the redesigned New session dialog (slice 4), written as PNGs
// for a comparison with the design boards. Opt in with
// `HENNERY_REDESIGN4_CAPTURES=<dir>`; without it the spec is skipped.
import { expect, test, type APIRequestContext, type Page } from '@playwright/test'
import { mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { startCollector, type Collector } from './collector'
import { spawnHennery } from './spawn'
import { defaultHostDir, fakeAgent, testHost, type TestHost } from './host'

const directory = process.env.HENNERY_REDESIGN4_CAPTURES
test.skip(!directory, 'HENNERY_REDESIGN4_CAPTURES names the output directory')

const select = (id: string, value: string, choices: string[]) => ({ id, name: id, category: id === 'effort' ? 'thought_level' : id, type: 'select', currentValue: value, options: choices.map(value => ({ value, name: value })) })
const options = [select('model', 'opus', ['opus', 'sonnet']), select('mode', 'default', ['default', 'bypass']), select('effort', 'low', ['low', 'high'])]

async function setup(page: Page, collector: Collector) {
  await page.goto(collector.setupLink)
  await page.getByLabel('Password', { exact: true }).fill('correct horse battery staple')
  await page.getByLabel('Password again', { exact: true }).fill('correct horse battery staple')
  await page.getByRole('button', { name: 'Set up', exact: true }).click()
  await page.getByRole('button', { name: 'Skip for now', exact: true }).click()
  await expect(page).toHaveURL(`${collector.origin}/sessions`)
}
async function pair(request: APIRequestContext, collector: Collector, host: TestHost) {
  const code = await (await request.post('/api/hosts/pairing-codes', { headers: { origin: collector.origin } })).json()
  expect(await host.join(`hennery host join ${collector.origin} ${code.code}`, ['--name', 'dev-box', '--no-runtime'])).toBe(0)
  const path = join(defaultHostDir(host.dir), 'host.toml')
  writeFileSync(path, `workspace_roots = [${JSON.stringify(realpathSync(host.dir))}]\n${readFileSync(path, 'utf8')}`)
  host.run()
  let id = ''
  await expect(async () => {
    const hosts = await (await request.get('/api/hosts')).json()
    const found = hosts.find((h: { name: string; connected: boolean }) => h.name === 'dev-box' && h.connected)
    expect(found).toBeTruthy(); id = found.host_id
  }).toPass({ timeout: 30_000 })
  return id
}
async function git(home: string, cwd: string, args: string[]): Promise<string> {
  const child = spawnHennery(['-C', cwd, ...args], home, {}, ['ignore', 'pipe', 'pipe'], 'git')
  let output = '', errors = ''
  child.stdout?.on('data', (chunk: Buffer) => { output += chunk.toString() })
  child.stderr?.on('data', (chunk: Buffer) => { errors += chunk.toString() })
  await new Promise<void>((resolve, reject) => {
    child.once('error', reject)
    child.once('close', code => code === 0 ? resolve() : reject(new Error(`scratch Git failed: ${errors}`)))
  })
  return output.trim()
}

for (const [width, appearance] of [[1280, 'light'], [1280, 'dark'], [390, 'light']] as const) {
  test(`new session screens at ${width}px ${appearance}`, async ({ browser }) => {
    test.setTimeout(180_000)
    const collector = await startCollector()
    const host = testHost(fakeAgent('claude', { config_options: options, chunks: ['Ready.'] }))
    const context = await browser.newContext({ baseURL: collector.origin, viewport: { width, height: width < 768 ? 844 : 960 }, reducedMotion: 'reduce', colorScheme: appearance })
    const page = await context.newPage()
    const shot = async (name: string) => {
      mkdirSync(directory!, { recursive: true })
      await page.evaluate(async () => { await document.fonts.ready })
      await page.screenshot({ path: join(directory!, `${name}-${width}-${appearance}.png`), fullPage: true, animations: 'disabled' })
    }
    try {
      await setup(page, collector)
      const hostId = await pair(context.request, collector, host)
      const cwd = join(realpathSync(host.dir), 'platform'); mkdirSync(cwd)
      await git(host.dir, cwd, ['init', '-q', '-b', 'main'])
      writeFileSync(join(cwd, 'README.md'), 'platform\n')
      await git(host.dir, cwd, ['add', 'README.md'])
      await git(host.dir, cwd, ['-c', 'user.name=Browser test', '-c', 'user.email=browser@example.invalid', 'commit', '-qm', 'base'])
      const remote = join(realpathSync(host.dir), 'platform-remote.git')
      await git(host.dir, realpathSync(host.dir), ['clone', '-q', '--bare', cwd, remote])
      await git(host.dir, cwd, ['remote', 'add', 'origin', remote])
      await git(host.dir, cwd, ['checkout', '-q', '-b', 'settlements-domain'])
      writeFileSync(join(cwd, 'README.md'), 'platform, changed\n')
      const headers = { origin: collector.origin }
      const started = await context.request.post('/api/sessions', { headers, data: { host_id: hostId, agent: 'claude', cwd } })
      expect(started.ok(), await started.text()).toBe(true)
      const source = (await started.json()).session_id
      expect((await context.request.patch(`/api/sessions/${source}`, { headers, data: { title: 'Settlements domain placement' } })).ok()).toBe(true)

      await page.goto('/new')
      const form = page.getByRole('form', { name: 'New session', exact: true })
      await expect(form.getByRole('radio', { name: 'Claude', exact: true })).toBeChecked()
      await shot('new-empty')
      await form.getByRole('textbox', { name: /^First message/ }).fill('Add retries to the payout export. Three attempts, then alert.')
      const project = form.getByRole('combobox', { name: /^Project/ })
      await project.fill(cwd)
      await page.keyboard.press('Escape')
      await expect(form.getByText('The hat comes from the folder.', { exact: true })).toBeVisible()
      await expect(form.getByText('1 session is working here', { exact: true })).toBeVisible()
      await expect(form.getByRole('radio', { name: 'In the folder', exact: true })).toHaveAccessibleDescription(/On settlements-domain now\./)
      await shot('new-folder')
      await form.getByRole('radio', { name: 'In a new worktree', exact: true }).check()
      await form.getByRole('radio', { name: 'Latest from origin', exact: true }).check()
      await expect(form.getByRole('img', { name: /^From main at/ })).toBeVisible()
      await expect(form.getByText('Uncommitted changes stay in the folder. The agent will not see them.', { exact: true })).toBeVisible()
      await form.getByRole('button', { name: 'Get the copy ready', exact: true }).click()
      await form.getByLabel('Command to run', { exact: true }).fill('npm ci')
      await form.getByLabel('Files to copy', { exact: true }).fill('.env')
      await form.getByRole('button', { name: 'Add file', exact: true }).click()
      await shot('new-worktree')
      await form.getByRole('button', { name: 'Done', exact: true }).click()
      await shot('new-worktree-summary')
      await page.getByRole('button', { name: /Host$/ }).click()
      await expect(page.getByRole('listbox', { name: 'Host', exact: true })).toBeVisible()
      await shot('new-hosts')
      await page.keyboard.press('Escape')
      await project.click()
      await expect(form.getByRole('listbox')).toBeVisible()
      await shot('new-pick')
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)

      await page.goto(`/sessions/${source}`)
      await page.getByRole('button', { name: 'Session actions', exact: true }).click()
      await page.getByRole('button', { name: 'New like this', exact: true }).click()
      const like = page.getByRole('dialog', { name: 'New like this', exact: true })
      await expect(like.getByRole('img', { name: /^From settlements-domain at/ })).toBeVisible()
      await expect(like.getByText('Settlements domain placement', { exact: true })).toBeVisible()
      await shot('like')
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true)
    } finally { await context.close(); await host.stop(); await collector.stop() }
  })
}
