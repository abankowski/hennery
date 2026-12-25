// Agents on hosts (redesign 2026-12 §9.1) against the real binary, the
// real path: a managed host whose packages come from a loopback server,
// and a program (the scripted stand-in agent, brotli-compressed as xAI
// ships Grok) that the owner turns on from Settings. Off, the download as
// it goes, the sign-in step, ready, New session, off again. No report is
// mocked: every row comes from what the host told the collector.
import { expect, test, type Page } from '@playwright/test'
import { createHash } from 'node:crypto'
import { appendFileSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createServer, type Server } from 'node:http'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { brotliCompressSync, gzipSync } from 'node:zlib'
import { startCollector, type Collector } from './collector'
import { FAKE_ACP, testHost, type TestHost } from './host'

const PASSWORD = 'correct horse battery staple'

function logsUnder(dir: string): string[] {
  const out: string[] = []
  const walk = (at: string) => { for (const entry of readdirSync(at, { withFileTypes: true })) { const path = join(at, entry.name); if (entry.isDirectory()) walk(path); else if (/\.log$|\/log\//.test(path)) out.push(path) } }
  try { walk(dir) } catch { /* gone already */ }
  return out
}

/** A gzip tarball of regular files (ustar headers), as npm publishes
 *  packages: nothing of the runner's `tar` is run. */
function tgzOf(files: [string, Buffer, number][]): Buffer {
  const blocks: Buffer[] = []
  for (const [name, body, mode] of files) {
    const header = Buffer.alloc(512)
    header.write(name, 0, 100, 'utf8')
    header.write(mode.toString(8).padStart(7, '0') + '\0', 100, 8, 'ascii')
    header.write('0000000\0', 108, 8, 'ascii')
    header.write('0000000\0', 116, 8, 'ascii')
    header.write(body.length.toString(8).padStart(11, '0') + '\0', 124, 12, 'ascii')
    header.write('00000000000\0', 136, 12, 'ascii')
    header.write('        ', 148, 8, 'ascii')
    header.write('0', 156, 1, 'ascii')
    header.write('ustar\0', 257, 6, 'ascii')
    header.write('00', 263, 2, 'ascii')
    let sum = 0
    for (const byte of header) sum += byte
    header.write(sum.toString(8).padStart(6, '0') + '\0 ', 148, 8, 'ascii')
    blocks.push(header, body, Buffer.alloc((512 - (body.length % 512)) % 512))
  }
  blocks.push(Buffer.alloc(1024))
  return gzipSync(Buffer.concat(blocks))
}

/** The fixture: the stand-in agent as `grok`'s platform package, served
 *  slowly enough for the download to be seen. */
interface Fixture { dir: string; server: Server; registry: string; manifest: string; gate: string }

async function fixture(): Promise<Fixture> {
  const dir = mkdtempSync(join(tmpdir(), 'hennery-e2e-agents-'))
  const program = readFileSync(FAKE_ACP)
  const br = brotliCompressSync(program)
  const archive = tgzOf([['package/package.json', Buffer.from(JSON.stringify({ name: '@x/grok-test', version: '1.0.116' })), 0o644], ['package/bin/grok.br', br, 0o644]])
  const file = (key: string) => ({
    package: `@x/grok-${key}`,
    url: `https://registry.npmjs.org/@x/grok-${key}/-/grok-${key}-1.0.116.tgz`,
    integrity: `sha512-${createHash('sha512').update(archive).digest('base64')}`,
    archive_size: archive.length,
    unpacked_size: br.length + 64,
    compressed: 'bin/grok.br',
    sha256: createHash('sha256').update(program).digest('hex'),
    size: program.length,
  })
  // The embedded manifest's adapters, with the served program as grok.
  const embedded = JSON.parse(readFileSync(resolve('../crates/hennery-host/manifest.json'), 'utf8')) as Record<string, unknown>
  const manifest = join(dir, 'manifest.json')
  writeFileSync(manifest, JSON.stringify({ ...embedded, programs: { grok: { package: '@x/grok', version: '1.0.116', args: ['--stdio'], platforms: { 'darwin-arm64': file('darwin-arm64'), 'linux-arm64': file('linux-arm64'), 'linux-x64': file('linux-x64') } } } }))
  const server = createServer((req, res) => {
    // The mirror replaces the registry's prefix: `/@x/grok-<platform>/-/…`.
    if (req.url && /^\/@x\/grok-[a-z0-9-]+\/-\/grok-[a-z0-9-]+-1\.0\.116\.tgz$/.test(req.url)) {
      res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Content-Length': String(archive.length) })
      // Half now, the rest after a pause: the page sees it downloading.
      res.write(archive.subarray(0, archive.length >> 1))
      setTimeout(() => { res.end(archive.subarray(archive.length >> 1)) }, 2500)
      return
    }
    res.writeHead(404, { 'Content-Length': '0' })
    res.end()
  })
  await new Promise<void>(done => server.listen(0, '127.0.0.1', done))
  const { port } = server.address() as { port: number }
  return { dir, server, registry: `http://127.0.0.1:${port}/`, manifest, gate: join(dir, 'signed-in') }
}

test.describe.configure({ mode: 'serial' })

let collector: Collector
let host: TestHost
let page: Page
let fx: Fixture

test.beforeAll(async ({ browser }) => {
  fx = await fixture()
  collector = await startCollector()
  host = testHost({
    managed: { registry: fx.registry, manifest: fx.manifest },
    // The program answers session/new as "not signed in" until the gate
    // file exists: the sign-in happens in a terminal, never here.
    agentEnv: { HENNERY_FAKE_ACP_SCRIPT: JSON.stringify({ chunks: ['Done.'], new_session_error: -32000, new_session_error_until: fx.gate, config_options: [{ id: 'model', name: 'Model', category: 'model', type: 'select', currentValue: 'g1', options: [{ value: 'g1', name: 'g1' }] }] }) },
  })
  const context = await browser.newContext({ baseURL: collector.origin, viewport: { width: 1280, height: 900 } })
  page = await context.newPage()
  const token = new URL(collector.setupLink).hash.slice(1)
  const setup = await page.request.post('/api/setup', { headers: { Origin: collector.origin }, data: { token, password: PASSWORD, public_url: collector.origin } })
  expect(setup.status()).toBe(201)
  const minted = await page.request.post('/api/hosts/pairing-codes', { headers: { Origin: collector.origin } })
  expect(minted.status()).toBe(201)
  const { code } = await minted.json() as { code: string }
  expect(await host.join(`hennery host join ${collector.origin} ${code}`, ['--name', 'managed host', '--no-runtime'])).toBe(0)
  host.run()
})

test.afterAll(async () => {
  // The host's own log, for a run that needs reading (`E2E_HOST_LOG`).
  const keep = process.env.E2E_HOST_LOG
  if (keep && host) for (const file of logsUnder(host.dir)) appendFileSync(keep, `--- ${file}\n` + readFileSync(file))
  try { await page?.context().close() } finally {
    try { await host?.stop() } finally {
      try { await collector?.stop() } finally {
        fx?.server.close()
        if (fx) rmSync(fx.dir, { recursive: true, force: true })
      }
    }
  }
})

const row = () => page.getByRole('list', { name: 'Grok on each host', exact: true }).getByRole('listitem', { name: 'managed host', exact: true })
const toggle = () => row().getByRole('switch', { name: 'Grok on managed host', exact: true })

test('Grok is off on a managed host, with "Off" in the menu and what happens next', async () => {
  await page.goto('/settings/agents/grok')
  await expect(async () => {
    await page.reload()
    await expect(row()).toContainText('Linux, online', { timeout: 1000 })
  }).toPass({ timeout: 60_000 })
  await expect(toggle()).toBeEnabled()
  await expect(toggle()).not.toBeChecked()
  await expect(page.getByText('The coding agent from xAI. Turn it on for each host where you want to use it.', { exact: true })).toBeVisible()
  await expect(page.getByRole('region', { name: 'Hosts', exact: true })).toContainText('Turning it on downloads version 1.0.116')
  await expect(page.getByRole('navigation', { name: 'Settings', exact: true }).locator('a[href="/settings/agents/grok"] .ag-off')).toHaveText('Off')
  await expect(page.getByRole('region', { name: 'What happens when you turn it on', exact: true })).toBeVisible()
})

test('turning it on downloads the program, which then asks to be signed in', async () => {
  await toggle().click()
  await expect(row().getByText('Downloading', { exact: true })).toBeVisible({ timeout: 15_000 })
  await expect(toggle()).toBeChecked()
  await expect(row().getByRole('progressbar', { name: 'Download', exact: true })).toBeVisible()
  // Landed, checked, run once, and probed for its sign-in: not signed in.
  await expect(row()).toContainText('Downloaded. One step left before you can use it.', { timeout: 60_000 })
  await expect(row().getByText('Sign in', { exact: true })).toBeVisible()
  await expect(row().getByText('hennery host login grok', { exact: true })).toBeVisible()
  await expect(row()).toContainText('Hennery does not see or store your password or token.')
  await expect(toggle()).toBeChecked()
  // Not in New session yet: the agent is on, but not launchable... it is
  // launchable, only not signed in: the picker says so.
  await page.goto('/new')
  const dialog = page.getByRole('dialog', { name: 'New session', exact: true })
  await expect(dialog.getByRole('radio', { name: /^Grok( |$)/ })).toBeDisabled({ timeout: 15_000 })
})

test('signed in on the host, "Check again" makes it ready, and New session offers it', async () => {
  writeFileSync(fx.gate, '')
  await page.goto('/settings/agents/grok?tab=hosts')
  await row().getByRole('button', { name: 'Check again', exact: true }).click()
  await expect(row()).toContainText('Version 1.0.116, signed in.', { timeout: 30_000 })
  await expect(row().getByText('Ready', { exact: true })).toBeVisible()
  await expect(page.getByRole('navigation', { name: 'Settings', exact: true }).locator('a[href="/settings/agents/grok"] .ag-off')).toHaveCount(0)
  await page.goto('/settings/hosts')
  await expect(page.getByRole('listitem', { name: 'managed host', exact: true })).toContainText('Runs Grok', { timeout: 15_000 })
  await page.goto('/new')
  const dialog = page.getByRole('dialog', { name: 'New session', exact: true })
  await expect(dialog.getByRole('radio', { name: /^Grok( |$)/ })).toBeEnabled({ timeout: 15_000 })
})

test('turning it off keeps the program and takes it out of New session', async () => {
  await page.goto('/settings/agents/grok?tab=hosts')
  await expect(toggle()).toBeChecked({ timeout: 15_000 })
  await toggle().click()
  await expect(toggle()).not.toBeChecked({ timeout: 15_000 })
  await expect(row()).toContainText('Linux, online')
  await expect(row().getByText('Ready', { exact: true })).toHaveCount(0)
  await page.goto('/new')
  const dialog = page.getByRole('dialog', { name: 'New session', exact: true })
  await expect(dialog.getByRole('radio', { name: /^Grok( |$)/ })).toHaveCount(0)
  // On again: nothing to download, and the sign-in still holds.
  await page.goto('/settings/agents/grok')
  await toggle().click()
  await expect(row()).toContainText('Version 1.0.116, signed in.', { timeout: 30_000 })
})
