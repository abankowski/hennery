import { render, screen, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import UsagePanel, { UsageMeter, approximateTotalsLine, costNote, incompleteLine, precisionNote, subagentLine, subagentTotalsLine } from './SessionUsage'
import type { SessionUsage, SubagentCalls, SubagentTotals } from '../generated/protocol'
import type { SessionUsageState } from '../hooks/useSessionUsage'

function fixture(): SessionUsage {
  const tokens = { input_tokens: 10, output_tokens: 5, cache_read_tokens: 80, cache_write_tokens: 5, total_tokens: 100 }
  const total = { tokens, models: [{ model: 'claude-test', tokens }], turns: 2, reported_turns: 1, since: '2026-11-02T10:00:00Z', cost: { amount: 2.31, currency: 'USD', observed_at: '2026-11-02T10:00:00Z', partial: true }, partial: true, reports_calls: false, wakes: 0 }
  return {
    session_id: 's', source: 'claude', context: { used: 124000, size: 200000, observed_at: new Date().toISOString() },
    last_turn: { turn_id: 't', outcome: 'completed', observed_at: new Date().toISOString(), usage: { source: 'claude', tokens, models: [] } },
    session: total, family: { totals: total, sessions: 3, reporting_sessions: 2, cost_reporting_sessions: 1, truncated: false },
    retention: { supported: true, requested: 'inherit', attached_request: 'inherit' },
  }
}
function state(data: SessionUsage | null): SessionUsageState {
  return { data, error: null, saving: false, setRetention: vi.fn(async () => {}), refresh: vi.fn(async () => {}) }
}
describe('observed session usage', () => {
  it('shows actual cache token share and labels incomplete accounting and cost', async () => {
    render(<UsagePanel state={state(fixture())} away={false} />)
    expect(screen.getByRole('meter', { name: 'Context used' })).toHaveAttribute('aria-valuenow', '124000')
    expect(screen.getByText('84% of input tokens came from cache')).toBeInTheDocument()
    expect(screen.getByText('2 of 3 sessions reporting tokens. 1 reporting cost.')).toBeInTheDocument()
    expect(within(screen.getByRole('region', { name: 'This session' })).getByText('≥ 100')).toBeInTheDocument()
    expect(screen.getByText('Reported by Claude, not your bill. Coverage unconfirmed.')).toBeInTheDocument()
    await userEvent.click(screen.getByText('By model'))
    expect(screen.getByText('Full accounting can include native subagents, compaction and helper calls, so these rows can exceed the main-loop total.')).toBeInTheDocument()
  })
  it('preserves missing cache counters and never invents an exact cache share', () => {
    const u = fixture()
    u.source = 'codex'; u.retention.supported = false; u.session.cost = null
    u.last_turn!.usage!.tokens.cache_write_tokens = null
    render(<UsagePanel state={state(u)} away={true} />)
    expect(screen.getByText('Some cache token counts were not reported.')).toBeInTheDocument()
    expect(screen.queryByText(/% of input tokens came from cache$/)).not.toBeInTheDocument()
    expect(screen.getByText('Not available for Codex on this host.')).toBeInTheDocument()
    expect(screen.queryByRole('radio')).not.toBeInTheDocument()
    expect(screen.getByText(/host unreachable$/)).toBeInTheDocument()
  })
  it('shows an unknown cancelled turn separately from known zero usage', () => {
    const u = fixture(); u.last_turn!.outcome = 'cancelled'; u.last_turn!.usage = null
    render(<UsagePanel state={state(u)} away={false} />)
    expect(screen.getByText(/^No token counts were reported for this turn/)).toBeInTheDocument()
    expect(screen.getByRole('region', { name: 'Last turn' })).toHaveTextContent('cancelled')
  })
  it('only requests retention on an explicit choice and explains deferred application', async () => {
    const u = fixture(); u.retention.requested = '1h'
    const s = state(u)
    render(<UsagePanel state={s} away={false} />)
    expect(s.setRetention).not.toHaveBeenCalled()
    expect(screen.getByText(/^Requested 1 hour for the main conversation/)).toHaveTextContent('Takes effect on the next resume.')
    expect(screen.getByText(/^Requested 1 hour for the main conversation/)).toHaveTextContent('Claude does not confirm the effective TTL.')
    await userEvent.click(screen.getByRole('radio', { name: '5 min' }))
    expect(s.setRetention).toHaveBeenCalledWith('5m')
  })
  // Subagent calls (ACP v2 `token_usage` on the subagents' own sessions):
  // one line under the number, saying whether the calls are outside the
  // counts (Codex), inside the model rows (Claude) or of unknown relation.
  const calls = (calls: number, total: number): SubagentCalls => ({ calls, tokens: { input_tokens: total - 100, output_tokens: 100, total_tokens: total, cache_read_tokens: 0, cache_write_tokens: 0 } })
  const totals = (over: Partial<SubagentTotals>): SubagentTotals => ({ calls: 7, turns: 3, tokens: calls(7, 12300).tokens, ...over })
  it('names subagent usage apart from, within or without relation to the counts', () => {
    expect(subagentLine({ ...calls(2, 5000), counted: 'apart' })).toBe('Subagents 5K in 2 calls, not in the counts above')
    expect(subagentLine({ ...calls(1, 5000), counted: 'within' })).toBe('Subagents 5K in 1 call, within the model rows')
    expect(subagentLine({ ...calls(2, 5000), counted: 'unknown' })).toBe('Subagents 5K in 2 calls')
    expect(subagentLine(null)).toBeNull()
    expect(subagentTotalsLine(totals({ apart: calls(7, 12300) }))).toBe('Subagents 12.3K in 7 calls over 3 turns, not included above')
    expect(subagentTotalsLine(totals({ within: calls(7, 12300) }))).toBe('Subagents 12.3K in 7 calls over 3 turns, within the model rows')
    expect(subagentTotalsLine(totals({ apart: calls(4, 8100), unknown: calls(3, 4200) }))).toBe('Subagents 12.3K in 7 calls over 3 turns, 8.1K not included above')
    expect(subagentTotalsLine(totals({ unknown: calls(7, 12300) }))).toBe('Subagents 12.3K in 7 calls over 3 turns')
    expect(subagentTotalsLine(totals({ calls: 8, tokens: calls(8, 13500).tokens, apart: calls(7, 12300), pending: calls(1, 1200) }))).toBe('Subagents 13.5K in 8 calls over 3 turns, not included above, 1.2K pending')
    expect(subagentTotalsLine(totals({ calls: 1, turns: 0, tokens: calls(1, 1200).tokens, pending: calls(1, 1200) }))).toBe('Subagents 1.2K in 1 call, 1.2K pending')
    expect(subagentTotalsLine(null)).toBeNull()
    const u = fixture()
    u.source = 'codex'
    u.last_turn!.usage!.subagents = { ...calls(2, 5000), counted: 'apart' }
    u.session = { ...u.session, reports_calls: true, subagents: totals({ apart: calls(7, 12300) }) }
    u.family.totals = { ...u.family.totals, subagents: totals({ calls: 9, turns: 4, tokens: calls(9, 17300).tokens, apart: calls(7, 12300), within: calls(2, 5000) }) }
    render(<UsagePanel state={state(u)} away={false} />)
    expect(within(screen.getByRole('region', { name: 'Last turn' })).getByText('Subagents 5K in 2 calls, not in the counts above')).toHaveClass('usage-note')
    expect(within(screen.getByRole('region', { name: 'This session' })).getByText('Subagents 12.3K in 7 calls over 3 turns, not included above')).toBeInTheDocument()
    expect(within(screen.getByRole('region', { name: 'Family' })).getByText('Subagents 17.3K in 9 calls over 4 turns, 12.3K not included above')).toBeInTheDocument()
    // The counts themselves are what they were.
    expect(within(screen.getByRole('region', { name: 'This session' })).getByText('≥ 100')).toBeInTheDocument()
  })
  // Grok (ACP v1): its count holds the subagents that ended in the turn, its
  // own price is a valuation on a plan, it marks a count it could not finish,
  // and it runs on after a subagent wakes it (Grok usage design 2026-12-27).
  it('names Grok\'s relation, incomplete counts, price and continuations', () => {
    expect(subagentLine({ ...calls(2, 23700), counted: 'within' }, true)).toBe('Subagents 23.7K in 2 calls, included in the counts above')
    expect(subagentLine({ ...calls(2, 23700), counted: 'apart' }, true)).toBe('Subagents 23.7K in 2 calls, not in the counts above')
    expect(subagentTotalsLine(totals({ within: calls(7, 12300) }), true)).toBe('Subagents 12.3K in 7 calls over 3 turns, included in the counts above')
    expect(subagentTotalsLine(totals({ within: calls(7, 12300) }))).toBe('Subagents 12.3K in 7 calls over 3 turns, within the model rows')
    const tokens = { input_tokens: 10, output_tokens: 5, cache_read_tokens: 80, cache_write_tokens: 5, total_tokens: 100 }
    expect(precisionNote({ source: 'grok', tokens, models: [], precision: 'incomplete' }, 'Grok')).toBe('Grok reported this count as incomplete.')
    expect(precisionNote({ source: 'grok', tokens, models: [] }, 'Grok')).toBeNull()
    expect(precisionNote({ source: 'grok', tokens, models: [], precision: 'exact' }, 'Grok')).toBeNull()
    const u = fixture()
    u.source = 'grok'; u.retention.supported = false
    u.last_turn!.usage = { source: 'grok', tokens, models: [{ model: 'grok-4.7-build', tokens }], precision: 'incomplete', cost: { amount: 0.054504, currency: 'USD', partial: false }, subagents: { ...calls(2, 23700), counted: 'within' } }
    u.session = { ...u.session, partial: false, wakes: 1, cost: { amount: 0.068668, currency: 'USD', observed_at: '2026-12-27T01:00:00Z', partial: false }, incomplete: { turns: 2, tokens: { ...tokens, total_tokens: 1200000 } }, subagents: totals({ within: calls(7, 12300) }) }
    expect(incompleteLine(u.session, 'Grok')).toBe('1.2M of it from 2 turns Grok reported as incomplete')
    expect(incompleteLine({ ...u.session, incomplete: { turns: 1, tokens } }, 'Grok')).toBe('100 of it from 1 turn Grok reported as incomplete')
    expect(incompleteLine({ ...u.session, incomplete: undefined }, 'Grok')).toBeNull()
    // The sum of prices holds subagents the count above leaves out.
    expect(costNote(u.session, 'Grok', false, true)).toBe('Priced by Grok, not your bill.')
    expect(costNote({ ...u.session, subagents: totals({ apart: calls(2, 23700) }) }, 'Grok', false, true)).toBe('Priced by Grok, subagents included, not your bill.')
    expect(costNote({ ...u.session, subagents: totals({ apart: calls(2, 23700) }) }, 'Grok', true, true)).toBe('Reported by runtimes, not your bill. Coverage unconfirmed.')
    expect(costNote({ ...u.session, cost: null }, 'Grok', false, true)).toBe('Grok has not reported cost.')
    u.family.totals = { ...u.family.totals, wakes: 3 }
    render(<UsagePanel state={state(u)} away={false} />)
    const last = screen.getByRole('region', { name: 'Last turn' })
    expect(within(last).getByText('Grok reported this count as incomplete.')).toBeInTheDocument()
    expect(within(last).getByText('Subagents 23.7K in 2 calls, included in the counts above')).toBeInTheDocument()
    const session = screen.getByRole('region', { name: 'This session' })
    expect(within(session).getByText('Main loop · 1 of 2 completed turns · 1 continuation after a subagent')).toBeInTheDocument()
    expect(within(session).getByText('Priced by Grok, not your bill.')).toBeInTheDocument()
    expect(within(session).getByText('$0.07')).toBeInTheDocument()
    expect(within(session).getByText('1.2M of it from 2 turns Grok reported as incomplete')).toBeInTheDocument()
    expect(within(session).getByText('Subagents 12.3K in 7 calls over 3 turns, included in the counts above')).toBeInTheDocument()
    const family = screen.getByRole('region', { name: 'Family' })
    expect(within(family).getByText('Main loop · 1 of 2 completed turns · 3 continuations after subagents')).toBeInTheDocument()
    expect(within(family).getByText('Reported by runtimes, not your bill. Coverage unconfirmed.')).toBeInTheDocument()
    expect(within(family).queryByText(/reported as incomplete$/)).not.toBeInTheDocument()
  })
  it('shows no subagent line for a runtime that reports no calls, nor for none', () => {
    const { unmount } = render(<UsagePanel state={state(fixture())} away={false} />)
    expect(document.querySelector('.usage-subagents')).toBeNull()
    unmount()
    const u = fixture(); u.session = { ...u.session, reports_calls: true }
    render(<UsagePanel state={state(u)} away={false} />)
    expect(document.querySelector('.usage-subagents')).toBeNull()
    expect(screen.queryByText(/^Subagent calls are not reported/)).not.toBeInTheDocument()
  })
  // A turn that ended without a count (turns without a summary, 2026-12-27):
  // its count is summed from its model calls and marked approximate, in
  // the turn and in the totals it entered.
  it('marks an approximate turn and says how much of a total is approximate', () => {
    const tokens = { input_tokens: 2000, output_tokens: 1000, cache_read_tokens: 40000, cache_write_tokens: 0, total_tokens: 43000 }
    expect(precisionNote({ source: 'codex', tokens, models: [], precision: 'approximate' }, 'Codex')).toBe("Approximate: summed from the turn's model calls; it ended without a count.")
    expect(precisionNote({ source: 'codex', tokens, models: [] }, 'Codex')).toBeNull()
    expect(precisionNote({ source: 'codex', tokens, models: [], precision: 'exact' }, 'Codex')).toBeNull()
    const base = fixture().session
    expect(approximateTotalsLine({ ...base, approximate: { turns: 2, tokens: { ...tokens, total_tokens: 300000 } } })).toBe('~300K of the total is summed from model calls of 2 turns that ended without a count')
    expect(approximateTotalsLine({ ...base, approximate: { turns: 1, tokens } })).toBe('~43K of the total is summed from model calls of 1 turn that ended without a count')
    expect(approximateTotalsLine({ ...base, approximate: { turns: 0, tokens: { ...tokens, total_tokens: 0 } } })).toBeNull()
    expect(approximateTotalsLine(base)).toBeNull()
    const u = fixture()
    u.source = 'codex'
    u.last_turn!.usage = { source: 'codex', tokens, models: [], precision: 'approximate' }
    u.session = { ...u.session, turns: 14, reported_turns: 12, partial: true, approximate: { turns: 2, tokens: { ...tokens, total_tokens: 300000 } } }
    render(<UsagePanel state={state(u)} away={false} />)
    const turn = screen.getByRole('region', { name: 'Last turn' })
    expect(within(turn).getByText('~43K')).toHaveClass('usage-number')
    expect(within(turn).getByText("Approximate: summed from the turn's model calls; it ended without a count.")).toHaveClass('usage-note')
    const session = screen.getByRole('region', { name: 'This session' })
    expect(within(session).getByText('Main loop · 12 of 14 completed turns · 2 approximate')).toBeInTheDocument()
    expect(within(session).getByText('~300K of the total is summed from model calls of 2 turns that ended without a count')).toHaveClass('usage-note')
    // The family has none: no line, and the turns note is unchanged.
    const family = screen.getByRole('region', { name: 'Family' })
    expect(within(family).getByText('Main loop · 1 of 2 completed turns')).toBeInTheDocument()
    expect(within(family).queryByText(/ended without a count$/)).not.toBeInTheDocument()
  })
  it('shows no approximate mark for an exact turn', () => {
    render(<UsagePanel state={state(fixture())} away={false} />)
    expect(document.querySelector('.usage-precision')).toBeNull()
    expect(screen.queryByText(/^~/)).not.toBeInTheDocument()
  })
  it('meter opens usage and does not infer cache expiry from context age', async () => {
    const open = vi.fn()
    render(<UsageMeter context={fixture().context} away={true} onClick={open} />)
    await userEvent.click(screen.getByRole('button', { name: /^Context 124K/ }))
    expect(open).toHaveBeenCalledTimes(1)
    expect(screen.getByText('62%')).toBeInTheDocument()
    expect(screen.queryByText(/^Cache expires/i)).not.toBeInTheDocument()
  })
})
