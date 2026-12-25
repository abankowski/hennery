import { describe, expect, it } from 'vitest'
import type { AgentReport, HostItem } from '../generated/protocol'
import { agentOptions, agentsOf, agentsRunning, hostsReady, hostsWith, otherAgentsOf, reportsOf, takesImages, type AgentInfo } from './agents'

const info = (agent: string, patch: Partial<AgentInfo> = {}): AgentInfo => ({
  agent,
  available: true,
  auth: 'unknown',
  cli: 'bundled',
  ...patch,
})

const report = (agent: string, patch: Partial<AgentReport> = {}): AgentReport => ({
  agent, enabled: true, state: 'ready', launchable: true, auth: 'unknown', own_cli: false, mcp_isolation: 'none', runtime_profile: 'generic', ...patch,
})
const hostWith = (agents: AgentReport[] | undefined, patch: Partial<HostItem> = {}): HostItem => ({
  mcp_source_policies: {}, host_id: 'h1', name: 'h1', platform: 'linux', host_version: '1', capabilities: [], default_hat_id: 'hat-a', workspace_roots: [], connected: true, created_at: '2026-10-01T10:00:00Z',
  ...(agents ? { agents } : {}), ...patch,
})

describe('agentsOf', () => {
  it('offers claude and codex, unchecked, for a host from before the reports, and what its hello named', () => {
    const got = agentsOf(undefined)
    expect(got.agents.map((a) => [a.agent, a.available, a.auth, a.cli])).toEqual([
      ['claude', true, 'unknown', 'given'],
      ['codex', true, 'unknown', 'given'],
    ])
    expect(got.other).toBe(true)
    expect(agentsOf(hostWith(undefined, { mcp_delivery: { gemini: 'default_hat_only' } })).agents.map(a => a.agent)).toEqual(['gemini'])
  })
  it('offers only the agents a host reports on and ready, with their sign-in', () => {
    const host = hostWith([
      report('claude', { auth: 'ok', version: '1.2.3' }),
      report('codex', { enabled: false, state: 'off', launchable: false }),
      report('grok', { enabled: false, state: 'downloading', launchable: false }),
      report('gemini', { auth: 'missing', own_cli: true }),
      // An installed version runs while a newer one is downloaded.
      report('pi', { state: 'downloading', launchable: true, version: '0.9.0' }),
    ])
    const got = agentsOf(host)
    expect(got.agents.map(a => [a.agent, a.auth, a.cli, a.adapter_version])).toEqual([
      ['claude', 'ok', 'bundled', '1.2.3'],
      ['gemini', 'missing', 'override', undefined],
      ['pi', 'unknown', 'bundled', '0.9.0'],
    ])
    expect(got.agents[1].note).toBe('Not signed in on this host: run `hennery host login gemini` there.')
    expect(agentOptions(got.agents).map(o => [o.agent, o.disabled !== undefined])).toEqual([['claude', false], ['gemini', true], ['pi', false]])
    expect(agentsRunning(host)).toEqual(['claude', 'gemini', 'pi'])
    expect(otherAgentsOf(host, 'claude')).toEqual(['gemini', 'pi'])
    expect(otherAgentsOf(undefined, 'codex')).toEqual(['claude'])
    expect(reportsOf(host)).toHaveLength(5)
  })
  it('tells where an agent is on, and where it is ready', () => {
    const on = hostWith([report('grok', { state: 'downloading', launchable: false })], { host_id: 'h1' })
    const ready = hostWith([report('grok')], { host_id: 'h2' })
    const off = hostWith([report('grok', { enabled: false, state: 'off', launchable: false })], { host_id: 'h3' })
    const revoked = hostWith([report('grok')], { host_id: 'h4', revoked_at: '2026-10-03T10:00:00Z' })
    const older = hostWith(undefined, { host_id: 'h5' })
    const signIn = hostWith([report('grok', { auth: 'missing' })], { host_id: 'h6' })
    expect(hostsWith([on, ready, off, revoked, older, signIn], 'grok').map(h => h.host_id)).toEqual(['h1', 'h2', 'h6'])
    expect(hostsReady([on, ready, off, revoked, older, signIn], 'grok').map(h => h.host_id)).toEqual(['h2'])
    expect(hostsReady([older], 'claude').map(h => h.host_id)).toEqual(['h5'])
    expect(hostsWith(null, 'grok')).toEqual([])
  })
})

describe('agentOptions', () => {
  it('lists only available agents', () => {
    expect(agentOptions([info('claude'), info('codex', { available: false })]).map((o) => o.agent)).toEqual([
      'claude',
    ])
  })

  it('disables an agent whose auth is missing, with its note', () => {
    const [opt] = agentOptions([info('codex', { auth: 'missing', note: 'Run `codex login` on the host.' })])
    expect(opt.disabled).toBe('Run `codex login` on the host.')
  })

  it('disables an agent whose auth is missing even without a note', () => {
    const [opt] = agentOptions([info('codex', { auth: 'missing' })])
    expect(opt.disabled).toBe('Not signed in on this host.')
  })

  it('allows an agent whose auth is unknown or ok', () => {
    const opts = agentOptions([info('claude', { auth: 'unknown' }), info('codex', { auth: 'ok' })])
    expect(opts.map((o) => o.disabled)).toEqual([undefined, undefined])
  })
})

describe('takesImages', () => {
  it('hides images only for an agent known to take none', () => {
    expect(takesImages({ images: false })).toBe(false)
    expect(takesImages({ images: true })).toBe(true)
    expect(takesImages({})).toBe(true)
  })
})

describe('otherAgentsOf', () => {
  it('lists the agents the host announced without the session’s own, two at most, else the built-in profiles', async () => {
    const { otherAgentsOf } = await import('./agents')
    const announced = { mcp_delivery: { codex: 'isolated' as const, claude: 'isolated' as const, gemini: 'default_hat_only' as const } }
    expect(otherAgentsOf(announced, 'codex')).toEqual(['claude', 'gemini'])
    expect(otherAgentsOf(announced, 'other')).toEqual(['codex', 'claude'])
    expect(otherAgentsOf({ mcp_delivery: { claude: 'isolated' } }, 'claude')).toEqual([])
    expect(otherAgentsOf(undefined, 'claude')).toEqual(['codex'])
    expect(otherAgentsOf({}, 'my-agent')).toEqual(['claude', 'codex'])
  })
})
