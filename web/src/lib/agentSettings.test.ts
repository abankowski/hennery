import { describe, expect, it } from 'vitest'
import { hat, host } from '../test-fixtures'
import { catalog, select } from '../test-launch-catalog'
import { choiceName, hostValue, inheritedLabel, lastRead, notOfferedOn, ownCount, riskWarnings, rowWords, sessionGets, settingRows, strictKey, type HostReading } from './agentSettings'

const laptop: HostReading = { host: host(), catalog }
const studio: HostReading = { host: host({ host_id: 'host-2', name: 'studio' }), catalog: { ...catalog, config_options: [select('model', ['haiku', 'opus']), select('mode', ['default'])], defaults: { model: 'haiku', mode: 'default' } } }
const offline: HostReading = { host: host({ host_id: 'host-3', name: 'robot-dev', connected: false, last_seen_at: '2026-10-19T12:00:00Z' }), catalog: null }
const now = Date.parse('2026-10-22T12:00:00Z')

describe('the rows of an agent page', () => {
  it('puts the model and the mode first, joins what every host offers, keeps a saved key no host has, and ends with the protocol', () => {
    const rows = settingRows('claude', [laptop, studio], { retired: 'x' })
    expect(rows.map(row => row.key)).toEqual(['model', 'mode', 'effort', 'fast', 'retired', 'sandbox', 'protocol'])
    expect(rows[0].choices.map(c => c.value)).toEqual(['opus', 'sonnet', 'haiku'])
    expect(rows.find(row => row.key === 'retired')?.choices).toEqual([])
  })
  it('names the known rows in the design’s words, per agent', () => {
    expect(rowWords('claude', 'mode')).toEqual({ title: 'Permission mode', hint: 'When Claude stops to ask you.' })
    expect(rowWords('codex', 'mode')).toEqual({ title: 'Approval mode', hint: 'What Codex may do without asking.' })
    expect(rowWords('claude', 'fast').title).toBe('Fast mode')
    expect(rowWords('claude', 'effort').hint).toBe('How long it thinks. Higher is slower and uses more tokens.')
  })
  it('says what the hosts use when a hat sets nothing: one value, differing values, or none', () => {
    const rows = settingRows('claude', [laptop, studio])
    expect(inheritedLabel(rows.find(r => r.key === 'mode')!, [laptop, studio])).toBe('default (from the host)')
    expect(inheritedLabel(rows.find(r => r.key === 'model')!, [laptop, studio])).toBe('From the host (differs per host)')
    expect(inheritedLabel(rows.find(r => r.key === 'model')!, [offline])).toBe('Same as the host')
    expect(inheritedLabel(rows.find(r => r.key === 'protocol')!, [laptop])).toBe('v1 (the default)')
  })
  it('names the value for all hats where there is one, and lays it under a hat’s own in the result', () => {
    const rows = settingRows('claude', [laptop, studio])
    const shared = { mode: 'bypass', protocol: 'v2-v1' as const, axes: { effort: 'high' } }
    expect(inheritedLabel(rows.find(r => r.key === 'mode')!, [laptop, studio], shared)).toBe('bypass (for all hats)')
    expect(inheritedLabel(rows.find(r => r.key === 'protocol')!, [laptop], shared)).toBe('v2, fall back to v1 (for all hats)')
    expect(inheritedLabel(rows.find(r => r.key === 'model')!, [laptop, studio], shared)).toBe('From the host (differs per host)')
    const gets = sessionGets(laptop as HostReading & { catalog: typeof catalog }, { mode: 'default' }, shared)
    expect(gets.values).toMatchObject({ model: 'opus', mode: 'default', effort: 'high', protocol: 'v2-v1' })
    const onStudio = studio as HostReading & { catalog: typeof catalog }
    expect(sessionGets(onStudio, { mode: 'default' }, shared).missing).toEqual([])
    expect(sessionGets(onStudio, {}, shared).missing).toEqual(['mode'])
  })
  it('reads a host’s own value only when its catalogue offers it', () => {
    expect(hostValue(laptop, 'model')).toBe('opus')
    expect(hostValue(laptop, 'protocol')).toBe('v1')
    expect(hostValue(offline, 'model')).toBeUndefined()
    expect(choiceName(settingRows('claude', [laptop])[3], true)).toBe('On')
  })
})

describe('what a hat’s values mean on the hosts', () => {
  it('finds the hosts that no longer offer a saved value, and whether the key is a security one', () => {
    expect(notOfferedOn([laptop, studio], 'model', 'sonnet').map(h => h.name)).toEqual(['studio'])
    expect(notOfferedOn([laptop, studio], 'model', 'opus')).toEqual([])
    expect(strictKey([laptop], 'mode')).toBe(true)
    expect(strictKey([laptop], 'effort')).toBe(false)
  })
  it('warns in the design’s words when the mode lets the agent act without asking', () => {
    expect(riskWarnings('claude', 'Acme', [laptop, studio], { mode: 'bypass' })).toEqual(['New Claude sessions in Acme act without asking you first.'])
    expect(riskWarnings('claude', 'Acme', [laptop], { mode: 'default' })).toEqual([])
    expect(riskWarnings('claude', 'Acme', [{ ...laptop, catalog: { ...catalog, security: { known: true, axes: { mode: ['default'], sandbox: [true] } } } }], { axes: { sandbox: false } })).toEqual(['Sandbox is outside the agent’s permission baseline. The agent may act with fewer prompts.'])
  })
  it('counts a hat’s own values, the MCP choice among them', () => {
    expect(ownCount({ hat_id: 'hat-b', agent: 'claude', revision: 1, config: { model: 'opus', axes: { fast: false } } }, hat(), 'claude')).toBe(2)
    expect(ownCount(null, hat({ mcp_source_overrides: { claude: { policy: 'managed_only', revision: 1 } } }), 'claude')).toBe(1)
    expect(ownCount(null, hat({ mcp_source_overrides: { claude: { policy: null, revision: 1 } } }), 'claude')).toBe(0)
  })
  it('combines a hat’s values with a host’s, and names the saved keys the host lacks', () => {
    const gets = sessionGets(laptop as HostReading & { catalog: typeof catalog }, { model: 'sonnet', mode: 'retired', axes: { effort: 'high' } })
    expect(gets.values).toMatchObject({ model: 'sonnet', effort: 'high', protocol: 'v1' })
    expect(gets.missing).toEqual(['mode'])
  })
})

describe('when a host was last read', () => {
  it('says offline with the time last seen, not read yet, just now, or how long ago', () => {
    expect(lastRead(offline, now)).toBe('Offline, 3 days ago')
    expect(lastRead({ host: host(), catalog: { ...catalog, freshness: 'unknown' } }, now)).toBe('Not read yet')
    expect(lastRead(laptop, now)).toBe('Just now')
    expect(lastRead({ host: host(), catalog: { ...catalog, freshness: 'cached', saved_at: now / 1000 - 120 } }, now)).toBe('2 min ago')
    expect(lastRead({ host: host(), catalog: null, error: 'boom' }, now)).toBe('Could not read')
  })
})
