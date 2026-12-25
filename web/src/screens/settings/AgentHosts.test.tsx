// The agent page's Hosts section (redesign 2026-12 §9.1): every state a
// host row can be in, the switch and its confirmation, the sign-in box and
// "Check again", and what the page shows while the agent is on no host.
import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { AgentReport, HostItem } from '../../generated/protocol'
import { host } from '../../test-fixtures'
import { json, type Answer } from '../../test-server'
import { open as openSettings } from './hats-harness'

const media = (desktop: boolean) => vi.stubGlobal('matchMedia', () => ({ matches: desktop, addEventListener() {}, removeEventListener() {} }))
beforeEach(() => media(true))
afterEach(() => { vi.unstubAllGlobals(); history.replaceState(null, '', '/') })

const report = (agent: string, patch: Partial<AgentReport> = {}): AgentReport => ({
  agent, enabled: true, state: 'ready', launchable: true, auth: 'unknown', own_cli: false, mcp_isolation: 'none', runtime_profile: 'generic', version: '1.0.116', ...patch,
})
const grokOff = (patch: Partial<AgentReport> = {}) => report('grok', { enabled: false, state: 'off', launchable: false, download_size: 62 * 1024 * 1024, version: '1.0.116', ...patch })
// What the host sends during a first download: the switch is not recorded
// yet (`enabled` is what it lands with), and nothing is launchable.
const grokDownloading = (done: number, patch: Partial<AgentReport> = {}) => report('grok', { enabled: true, state: 'downloading', launchable: false, download_size: 62 * 1024 * 1024, progress: { done: done * 1024 * 1024, total: 62 * 1024 * 1024 }, ...patch })
const switching: Partial<HostItem> = { capabilities: ['resolve_path', 'agent_switch'], agents_fixed: false, agents_reported_at: '2026-10-02T10:00:00Z' }
const devBox = (agents: AgentReport[], patch: Partial<HostItem> = {}) => host({ host_id: 'dev', name: 'dev-box', ...switching, agents, ...patch })
const studio = (agents: AgentReport[], patch: Partial<HostItem> = {}) => host({ host_id: 'studio', name: 'studio', platform: 'darwin-arm64', ...switching, agents, ...patch })

/** The hosts the server answers: a test replaces them as a change lands,
 *  so every reader (the scope, the page) sees the same list. */
const served = { hosts: [] as HostItem[] }
function open(hosts: HostItem[], routes: Record<string, Answer | Answer[]> = {}, path = '/settings/agents/grok') {
  served.hosts = hosts
  return openSettings(path, {
    'GET /api/hosts': () => json(200, served.hosts),
    'GET /api/session-defaults?agent=grok': json(200, { agent: 'grok', revision: 0, config: {} }),
    'GET /api/hats/hat-a/session-defaults?agent=grok': json(404, { code: 'not_found', message: 'none' }),
    'GET /api/hats/hat-b/session-defaults?agent=grok': json(404, { code: 'not_found', message: 'none' }),
    'GET /api/hosts/dev/projects': json(200, { home: '/home/u', recents_hat_id: 'hat-a', recents: [], items: [] }),
    'GET /api/hosts/studio/projects': json(200, { home: '/Users/u', recents_hat_id: 'hat-a', recents: [], items: [] }),
    ...routes,
  }, ['session_defaults'])
}
const row = async (name: string, agent = 'Grok') => within(await screen.findByRole('list', { name: `${agent} on each host` })).findByRole('listitem', { name })
const toggle = (li: HTMLElement) => within(li).getByRole('switch')

describe('an agent on no host', () => {
  it('shows only the Hosts section, each host as off, offline or too old, and what happens next', async () => {
    open([
      devBox([grokOff()]),
      studio([grokOff()], { connected: false, last_seen_at: '2026-10-02T17:20:00Z' }),
      host({ host_id: 'old', name: 'robot-dev', host_version: '0.16.2', agents: undefined }),
      host({ host_id: 'fresh', name: 'fresh', capabilities: ['resolve_path', 'agent_switch'], agents: undefined }),
    ])
    expect(await screen.findByRole('heading', { level: 1, name: 'Grok' })).toBeVisible()
    expect(await screen.findByText('The coding agent from xAI. Turn it on for each host where you want to use it.')).toBeVisible()
    expect(screen.queryByRole('navigation', { name: 'Where these settings apply' })).toBeNull()
    expect(screen.queryByRole('region', { name: 'Grok for all hats' })).toBeNull()
    expect(screen.getByRole('region', { name: 'Hosts' })).toHaveTextContent('Turning it on downloads version 1.0.116, about 62 MB. Later versions come with Hennery updates.')
    const dev = await row('dev-box')
    expect(dev).toHaveTextContent('Linux, online')
    expect(toggle(dev)).not.toBeChecked()
    expect(toggle(dev)).toBeEnabled()
    const off = await row('studio')
    expect(off).toHaveTextContent(/Offline, last seen .*\. You can turn it on when the host is back\./)
    expect(within(off).getByText('Offline')).toBeVisible()
    expect(toggle(off)).toBeDisabled()
    const old = await row('robot-dev')
    expect(old).toHaveTextContent('Has Hennery 0.16.2. Update Hennery there first, then turn Grok on.')
    expect(within(old).getByText('Update needed')).toBeVisible()
    expect(toggle(old)).toBeDisabled()
    // Can switch, but has not reported yet: not "Update needed".
    const fresh = await row('fresh')
    expect(fresh).toHaveTextContent('Asking the host where Grok stands.')
    expect(within(fresh).getByText('Asking')).toBeVisible()
    expect(toggle(fresh)).toBeDisabled()
    const next = screen.getByRole('region', { name: 'What happens when you turn it on' })
    expect(within(next).getAllByRole('listitem').map(li => li.textContent)).toEqual([
      'The host downloads Grok and checks the file. Running sessions are not interrupted.',
      'You sign in once in a terminal on that host, with your own Grok account.',
      'Grok appears in New session for that host, and its settings appear on this page.',
    ])
    expect(document.querySelector('a[href="/settings/agents/grok"] .ag-off')).toHaveTextContent('Off')
    expect(document.querySelector('a[href="/settings/agents/claude"] .ag-off')).toBeNull()
  })

  it('turns the agent on with the name and the switch alone, and shows the download as it goes', async () => {
    const downloading = devBox([grokDownloading(38)])
    const server = open([devBox([grokOff()])], {
      'PUT /api/hosts/dev/agents/grok': () => { served.hosts = [downloading]; return json(200, downloading) },
    })
    const dev = await row('dev-box')
    await userEvent.click(toggle(dev))
    // Once the download lands, the host reports it as waiting for a sign-in.
    setTimeout(() => { served.hosts = [devBox([report('grok', { auth: 'missing' })])] }, 2000)
    await waitFor(() => expect(within(dev).getByText('Downloading')).toBeVisible())
    const put = server.sent.find(c => c.method === 'PUT' && c.path === '/api/hosts/dev/agents/grok')
    expect(put?.body).toEqual({ enabled: true })
    expect(within(dev).getByRole('progressbar', { name: 'Download' })).toHaveAttribute('aria-valuenow', '61')
    expect(dev).toHaveTextContent('38 MB of 62 MB')
    expect(toggle(dev)).toBeChecked()
    // Turned off while it downloads: the switch shows it, and the row says
    // the download finishes with the agent off.
    served.hosts = [devBox([grokDownloading(50, { enabled: false })])]
    await waitFor(() => expect(screen.getByRole('listitem', { name: 'dev-box' })).toHaveTextContent('Turned off. The download finishes, and Grok stays off.'), { timeout: 5000 })
    expect(toggle(screen.getByRole('listitem', { name: 'dev-box' }))).not.toBeChecked()
    served.hosts = [devBox([grokDownloading(60)])]
    // The list is read again while it downloads, until it lands.
    await waitFor(() => expect(screen.getByRole('listitem', { name: 'dev-box' })).toHaveTextContent('Downloaded. One step left before you can use it.'), { timeout: 5000 })
  })
})

describe('an agent on a host', () => {
  it('shows the Hosts tab with the sign-in command, copies it, checks again, and shows ready and failed hosts', async () => {
    const hosts = [
      devBox([report('grok', { state: 'failed', enabled: false, launchable: false, note: 'dev-box could not reach registry.npmjs.org. Check its network connection.' })]),
      studio([report('grok', { auth: 'missing' })]),
      host({ host_id: 'lab', name: 'lab', ...switching, agents: [report('grok', { auth: 'ok' })] }),
      host({ host_id: 'edge', name: 'edge', ...switching, agents: [report('grok', { auth: 'unknown' })] }),
    ]
    const server = open(hosts, {
      'POST /api/hosts/studio/runtime-catalog?agent=grok&cwd=%2FUsers%2Fu': json(409, { code: 'auth_required', message: 'not signed in' }),
    }, '/settings/agents/grok?tab=hosts')
    const tabs = await screen.findByRole('navigation', { name: 'Where these settings apply' })
    expect(within(tabs).getByRole('link', { name: 'Hosts' })).toHaveAttribute('aria-current', 'page')
    expect(screen.getByText('What a new Grok session starts with, and the hosts it runs on.')).toBeVisible()
    const dev = await row('dev-box')
    expect(dev).toHaveTextContent('Grok could not be turned on. Nothing changed on this host.')
    expect(within(dev).getByText('Download failed')).toBeVisible()
    expect(dev).toHaveTextContent('dev-box: dev-box could not reach registry.npmjs.org. Check its network connection.')
    expect(toggle(dev)).not.toBeChecked()
    expect(within(dev).getByRole('button', { name: 'Try again' })).toBeEnabled()
    const st = await row('studio')
    expect(st).toHaveTextContent('Downloaded. One step left before you can use it.')
    expect(within(st).getByText('Sign in')).toBeVisible()
    expect(toggle(st)).toBeChecked()
    expect(within(st).getByText('hennery host login grok')).toBeVisible()
    expect(st).toHaveTextContent('This opens Grok’s own sign-in. Hennery does not see or store your password or token.')
    const write = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText: write } })
    await userEvent.click(within(st).getByRole('button', { name: 'Copy the command for studio' }))
    expect(write).toHaveBeenCalledWith('hennery host login grok')
    await userEvent.click(within(st).getByRole('button', { name: 'Check again' }))
    await waitFor(() => expect(server.sent.some(c => c.method === 'POST' && c.path.startsWith('/api/hosts/studio/runtime-catalog'))).toBe(true))
    await waitFor(() => expect(server.sent.filter(c => c.method === 'GET' && c.path === '/api/hosts').length).toBeGreaterThan(1))
    const lab = await row('lab')
    expect(lab).toHaveTextContent('Version 1.0.116, signed in.')
    expect(within(lab).getByText('Ready')).toBeVisible()
    expect(within(lab).queryByText('hennery host login grok')).toBeNull()
    // Not checked: one line and a small check, no command.
    const edge = await row('edge')
    expect(edge).toHaveTextContent('Version 1.0.116, sign-in not checked.')
    expect(within(edge).getByRole('button', { name: 'Check sign-in' })).toBeVisible()
    expect(within(edge).queryByText('hennery host login grok')).toBeNull()
    expect(within(edge).queryByRole('button', { name: 'Copy the command for edge' })).toBeNull()
  })

  it('keeps an installed version launchable while a newer pinned one downloads, or failed to', async () => {
    const hosts = [
      devBox([report('grok', { state: 'downloading', launchable: true, version: '1.0.100', download_size: 62 * 1024 * 1024, progress: { done: 10 * 1024 * 1024, total: 62 * 1024 * 1024 }, note: 'grok runs 1.0.100 until the pinned 1.0.116 is downloaded' })]),
      studio([report('grok', { state: 'failed', launchable: true, version: '1.0.100', download_size: 62 * 1024 * 1024, note: 'studio could not reach registry.npmjs.org.' })]),
    ]
    open(hosts, {}, '/settings/agents/grok?tab=hosts')
    const dev = await row('dev-box')
    expect(dev).toHaveTextContent('Version 1.0.100 runs. Downloading the newer Grok pinned by Hennery.')
    expect(within(dev).getByText('Downloading')).toBeVisible()
    expect(toggle(dev)).toBeChecked()
    const st = await row('studio')
    expect(st).toHaveTextContent('Version 1.0.100 runs. The newer Grok pinned by Hennery could not be downloaded.')
    expect(within(st).getByText('Update failed')).toBeVisible()
    expect(toggle(st)).toBeChecked()
    expect(within(st).getByRole('button', { name: 'Try again' })).toBeEnabled()
    // Still on a host, so the page has its tabs, not the hosts-only view.
    expect(screen.getByRole('navigation', { name: 'Where these settings apply' })).toBeVisible()
  })

  it('confirms turning it off where sessions use it, and turns it off at once where none does', async () => {
    const hosts = [devBox([report('codex', { auth: 'ok', version: '0.180.0' })]), studio([report('codex', { auth: 'ok', version: '0.180.0' })])]
    const server = open(hosts, {
      'GET /api/session-defaults?agent=codex': json(200, { agent: 'codex', revision: 0, config: {} }),
      'GET /api/hats/hat-a/session-defaults?agent=codex': json(404, { code: 'not_found', message: 'none' }),
      'GET /api/hats/hat-b/session-defaults?agent=codex': json(404, { code: 'not_found', message: 'none' }),
      'GET /api/view/sessions?lifecycle=starting%2Cactive%2Cparked%2Cfailed': json(200, { epoch: 'e1', revision: 1, sessions: [
        { session_id: 's1', title: 'One', host_id: 'studio', agent: 'codex', cwd: '/w', hat_id: 'hat-a', lifecycle: 'active', activity: 'running', presumed_parked: false, question_waits: false, operator_attention: 0, created_at: '2026-10-02T10:00:00Z', last_event_at: '2026-10-02T10:00:00Z' },
        { session_id: 's2', title: 'Two', host_id: 'studio', agent: 'codex', cwd: '/w', hat_id: 'hat-a', lifecycle: 'active', activity: 'running', presumed_parked: false, question_waits: false, operator_attention: 0, created_at: '2026-10-02T10:00:00Z', last_event_at: '2026-10-02T10:00:00Z' },
      ] }),
      'PUT /api/hosts/studio/agents/codex': json(200, studio([report('codex', { enabled: false, state: 'off', launchable: false, version: '0.180.0' })])),
      'PUT /api/hosts/dev/agents/codex': json(200, devBox([report('codex', { enabled: false, state: 'off', launchable: false, version: '0.180.0' })])),
    }, '/settings/agents/codex?tab=hosts')
    const st = await row('studio', 'Codex')
    await waitFor(() => expect(st).toHaveTextContent('2 sessions are using it.'))
    await userEvent.click(toggle(st))
    const dialog = await screen.findByRole('dialog', { name: 'Turn off Codex on studio?' })
    expect(dialog).toHaveTextContent('New sessions on studio cannot use Codex.')
    expect(dialog).toHaveTextContent('2 sessions are using it now. They keep running. Once they park, you can resume them only after you turn Codex on again.')
    expect(dialog).toHaveTextContent('Session history and your Codex sign-in on studio stay.')
    expect(server.sent.some(c => c.method === 'PUT')).toBe(false)
    await userEvent.click(within(dialog).getByRole('button', { name: 'Turn off' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    await waitFor(() => expect(toggle(screen.getByRole('listitem', { name: 'studio' }))).not.toBeChecked())
    expect(server.sent.find(c => c.method === 'PUT' && c.path === '/api/hosts/studio/agents/codex')?.body).toEqual({ enabled: false })
    const dev = await row('dev-box', 'Codex')
    await userEvent.click(toggle(dev))
    await waitFor(() => expect(server.sent.find(c => c.method === 'PUT' && c.path === '/api/hosts/dev/agents/codex')?.body).toEqual({ enabled: false }))
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('says why a fixed list cannot be switched and shows the host refusing a switch', async () => {
    const hosts = [
      devBox([report('grok')], { agents_fixed: true }),
      studio([grokOff()]),
    ]
    open(hosts, { 'PUT /api/hosts/studio/agents/grok': json(409, { code: 'switch_failed', message: 'host.toml is read-only' }) }, '/settings/agents/grok?tab=hosts')
    const dev = await row('dev-box')
    expect(dev).toHaveTextContent('Started with its own agent commands: Grok is on there, and the switch does nothing.')
    expect(toggle(dev)).toBeDisabled()
    expect(toggle(dev)).toBeChecked()
    const st = await row('studio')
    await userEvent.click(toggle(st))
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not change Grok on studio. host.toml is read-only')
    expect(toggle(screen.getByRole('listitem', { name: 'studio' }))).not.toBeChecked()
  })
})
