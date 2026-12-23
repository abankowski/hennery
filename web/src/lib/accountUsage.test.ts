import { describe, expect, it } from 'vitest'
import type { AccountUsage } from '../generated/protocol'
import { accountTitle, byAgent, headline, level, limitWord, meters, planWord, reportedAgo, resetShort, resetWhen, tileLabel, warning, windowWord } from './accountUsage'

const NOW = Date.parse('2026-12-22T15:00:00Z')
const at = (hours: number) => new Date(NOW + hours * 3600_000).toISOString()
function account(over: Partial<AccountUsage> = {}): AccountUsage {
  return {
    id: 'claude:me@example.com', agent: 'claude', account: { label: 'Claude Max', email: 'me@example.com', plan: 'max' },
    pools: [
      { pool_id: 'plan', label: 'Plan usage', meters: [
        { meter_id: 'five_hour', label: '5-hour limit', used_percent: 62, window: 'PT5H', resets_at: at(2) },
        { meter_id: 'seven_day', label: 'Weekly limit', used_percent: 31, window: 'P7D', resets_at: at(3 * 24) },
      ] },
      { pool_id: 'seven_day_opus', label: 'Opus weekly', meters: [{ meter_id: 'seven_day', label: 'Weekly limit', used_percent: 40, window: 'P7D', resets_at: at(3 * 24) }] },
    ],
    reported_at: at(-4 / 60), hats: [{ hat_id: 'acme', host_ids: ['dev'] }], ...over,
  }
}

describe('usage per account', () => {
  it('bands a percentage at 50, 75 and 90', () => {
    expect([0, 49.9, 50, 74, 75, 89, 90, 140].map(level)).toEqual([1, 1, 2, 2, 3, 3, 4, 4])
  })
  it('names a window from its ISO 8601 duration', () => {
    expect(windowWord('PT5H')).toBe('5 hours'); expect(windowWord('PT5H', true)).toBe('5h')
    expect(windowWord('P7D')).toBe('Week'); expect(windowWord('P1W')).toBe('Week'); expect(windowWord('P1M')).toBe('Month')
    expect(windowWord('P3D')).toBe('3 days'); expect(windowWord('nonsense')).toBeNull(); expect(windowWord(undefined)).toBeNull()
    expect(['5 hours', 'Week', 'Month', '3 days', null].map(limitWord)).toEqual(['5-hour limit', 'weekly limit', 'monthly limit', '3-day limit', null])
  })
  it('names the meters the way the page shows them and picks the fullest as the headline', () => {
    const rows = meters(account(), NOW)
    expect(rows.map(m => [m.name, m.short, m.percent, m.level])).toEqual([['5 hours', '5h', 62, 2], ['Week, all models', 'Week', 31, 1], ['Week, Opus', 'Week Opus', 40, 1]])
    expect(headline(account(), NOW)?.name).toBe('5 hours')
    const codex = account({ id: 'codex:me@example.com', agent: 'codex', account: { label: 'ChatGPT Plus' }, pools: [{ pool_id: 'codex', meters: [{ meter_id: 'primary', used_percent: 18, window: 'PT5H' }, { meter_id: 'secondary', used_percent: 44, window: 'P7D' }] }] })
    expect(meters(codex, NOW).map(m => m.name)).toEqual(['5 hours', 'Week'])
    expect(headline(codex, NOW)?.percent).toBe(44)
  })
  it('puts an exceeded meter first, counting one without a percentage as full', () => {
    const over = account({ pools: [{ pool_id: 'plan', meters: [{ meter_id: 'five_hour', used_percent: 30, window: 'PT5H' }, { meter_id: 'seven_day', window: 'P7D', status: 'exceeded', resets_at: at(20) }] }] })
    const head = headline(over, NOW)
    expect(head?.exceeded).toBe(true); expect(head?.percent).toBe(100); expect(head?.name).toBe('Week')
  })
  it('treats a meter past its reset as no reading: never the headline, never exhausted, named as renewed', () => {
    const stale = account({ pools: [{ pool_id: 'plan', meters: [{ meter_id: 'five_hour', used_percent: 100, status: 'exceeded', window: 'PT5H', resets_at: at(-1) }, { meter_id: 'seven_day', used_percent: 31, window: 'P7D', resets_at: at(72) }] }] })
    const rows = meters(stale, NOW)
    expect(rows.map(m => [m.name, m.renewed, m.percent, m.level, m.exceeded])).toEqual([['5 hours', true, null, null, false], ['Week', false, 31, 1, false]])
    expect(headline(stale, NOW)?.name).toBe('Week')
    expect(warning(stale, ['Acme'], NOW)).toBeNull()
    const only = account({ pools: [{ pool_id: 'plan', meters: [{ meter_id: 'five_hour', used_percent: 100, status: 'exceeded', window: 'PT5H', resets_at: at(-1) }] }] })
    expect(headline(only, NOW)).toBeNull()
    expect(tileLabel(only, ['Acme'], NOW)).toBe('Claude Max, limit renewed, no new report yet. Acme')
    // One second before the reset it still counts.
    expect(headline(account({ pools: [{ pool_id: 'plan', meters: [{ meter_id: 'five_hour', used_percent: 95, window: 'PT5H', resets_at: new Date(NOW + 1000).toISOString() }] }] }), NOW)?.percent).toBe(95)
  })
  it('says when a meter resets relative to today', () => {
    expect(resetWhen(at(2), NOW)).toMatch(/^today /)
    expect(resetWhen(at(26), NOW)).toMatch(/^tomorrow /)
    expect(resetWhen(at(3 * 24), NOW)).toMatch(/^[A-Z][a-z]{2} /)
    expect(resetWhen(at(10 * 24), NOW)).toMatch(/^(\d+ [A-Z][a-z]{2}|[A-Z][a-z]{2} \d+) /)
    expect(resetWhen(null, NOW)).toBeNull(); expect(resetWhen('garbage', NOW)).toBeNull()
    expect(resetShort(at(2), NOW)).not.toMatch(/today/); expect(resetShort(null, NOW)).toBe('—')
  })
  it('says how long ago a report was taken', () => {
    expect(reportedAgo(at(-0.005), NOW)).toBe('just now')
    expect(reportedAgo(at(-4 / 60), NOW)).toBe('4 min ago')
    expect(reportedAgo(at(-3), NOW)).toBe('3 h ago')
    expect(reportedAgo(at(-50), NOW)).toBe('2 d ago')
  })
  it('reads the plan word off the label, else the raw plan', () => {
    expect(planWord(account())).toBe('Max')
    expect(planWord(account({ agent: 'codex', account: { label: 'ChatGPT Plus' } }))).toBe('Plus')
    expect(planWord(account({ account: { label: 'Claude', plan: 'team' } }))).toBe('Team')
    expect(planWord(account({ account: { label: 'API key' } }))).toBe('API key')
    expect(accountTitle(account({ account: { label: '  ', plan: 'max' } }))).toBe('Claude max')
  })
  it('labels a ring for a screen reader in each state', () => {
    expect(tileLabel(account(), ['Acme', 'Private'], NOW)).toBe('Claude Max, 62% of 5-hour limit used. Acme, Private')
    expect(tileLabel(account({ pools: [] }), [], NOW)).toBe('Claude Max, no usage reported.')
    const over = account({ pools: [{ pool_id: 'plan', meters: [{ meter_id: 'five_hour', label: '5-hour limit', used_percent: 100, status: 'exceeded', window: 'PT5H', resets_at: at(2) }] }] })
    expect(tileLabel(over, ['Robot'], NOW)).toMatch(/^Claude Max, limit reached, works again \d/)
    expect(tileLabel(account({ reported_at: at(-3) }), [], NOW)).toBe('Claude Max, 62% of 5-hour limit used, reported 3 h ago.')
  })
  it('warns from 90% and when a limit is reached, naming the hats', () => {
    expect(warning(account(), ['Acme'], NOW)).toBeNull()
    const near = account({ pools: [{ pool_id: 'plan', meters: [{ meter_id: 'five_hour', label: '5-hour limit', used_percent: 91, window: 'PT5H', resets_at: at(2) }] }] })
    expect(warning(near, ['Robot'], NOW)).toMatch(/^Close to the 5-hour limit\. New work in Robot may stop before \d/)
    expect(warning(near, ['Acme', 'Private', 'Robot'], NOW)).toContain('New work in Acme, Private and Robot may stop')
    const over = account({ pools: [{ pool_id: 'plan', meters: [{ meter_id: 'five_hour', label: '5-hour limit', status: 'exceeded', window: 'PT5H', resets_at: at(2) }] }] })
    expect(warning(over, [], NOW)).toMatch(/^The 5-hour limit is reached\. New work waits until \d/)
  })
  it('groups accounts by agent, agents by name', () => {
    const groups = byAgent([account({ id: 'codex:x', agent: 'codex' }), account(), account({ id: 'claude:y' })])
    expect(groups.map(g => [g.name, g.accounts.length])).toEqual([['Claude', 2], ['Codex', 1]])
  })
})
