import type { SessionUsageState } from '../hooks/useSessionUsage'
import type { CacheRetention, ContextUsage, ReportedCost, SubagentTotals, SubagentUsage, TokenUsage, TurnUsage, UsageTotals } from '../generated/protocol'
import { agentLabel } from '../lib/agent'
import { useId } from 'react'
import '../styles/usage.css'

export function tokenCount(n: number | null | undefined): string {
  return n == null ? '—' : new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 2 }).format(n)
}
function age(at: string): string {
  const seconds = Math.max(0, Math.floor((Date.now() - Date.parse(at)) / 1000))
  if (!Number.isFinite(seconds)) return 'at an unknown time'
  return seconds < 60 ? `${seconds}s ago` : seconds < 3600 ? `${Math.floor(seconds / 60)}m ago` : `${Math.floor(seconds / 3600)}h ago`
}
function percentage(context: ContextUsage | null | undefined) { return context && context.size > 0 ? Math.round(context.used / context.size * 100) : null }
function stale(context: ContextUsage | null | undefined) { return !!context && Date.now() - Date.parse(context.observed_at) > 120000 }
const count = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`
/** Where "within" subagent work sits: Claude's is in the model rows alone,
 *  Grok's in the turn's count itself (Grok usage design 2026-12-27). */
const withinWords = (grok: boolean) => grok ? 'included in the counts above' : 'within the model rows'
/** A turn's subagent calls (ACP v2 `token_usage` on their own sessions, or
 *  Grok's background subagents' turns) and whether they are outside the
 *  counts above (Codex, a Grok subagent that ended after the turn), inside
 *  them (Claude's model rows, Grok's count) or of unknown relation (then no
 *  claim). Null when none. */
export function subagentLine(s: SubagentUsage | null | undefined, grok = false): string | null {
  if (!s) return null
  const head = `Subagents ${tokenCount(s.tokens.total_tokens)} in ${count(s.calls, 'call')}`
  return s.counted === 'apart' ? `${head}, not in the counts above` : s.counted === 'within' ? `${head}, ${withinWords(grok)}` : head
}
/** A session's or family's subagent calls: what is outside the total above
 *  when all or part of it is, and what is pending a turn's end. */
export function subagentTotalsLine(t: SubagentTotals | null | undefined, grok = false): string | null {
  if (!t || t.calls === 0) return null
  let line = `Subagents ${tokenCount(t.tokens.total_tokens)} in ${count(t.calls, 'call')}`
  if (t.turns > 0) line += ` over ${count(t.turns, 'turn')}`
  const apart = t.apart?.tokens.total_tokens ?? 0, within = t.within?.tokens.total_tokens ?? 0, pending = t.pending?.tokens.total_tokens ?? 0
  const settled = t.tokens.total_tokens - pending
  if (apart > 0 && apart === settled) line += ', not included above'
  else if (within > 0 && within === settled) line += `, ${withinWords(grok)}`
  else if (apart > 0) line += `, ${tokenCount(apart)} not included above`
  if (pending > 0) line += `, ${tokenCount(pending)} pending`
  return line
}
/** How far a turn's count can be trusted, when it is not the runtime's own
 *  exact count: Grok's `usageIsIncomplete`, or a count summed from the turn's
 *  model calls because it ended without one (turns without a summary,
 *  2026-12-27). Null for an exact count. */
export function precisionNote(usage: TurnUsage, source: string): string | null {
  if (usage.precision === 'approximate') return "Approximate: summed from the turn's model calls; it ended without a count."
  return usage.precision === 'incomplete' ? `${source} reported this count as incomplete.` : null
}
/** The part of a total whose turns the runtime reported as incomplete. */
export function incompleteLine(t: UsageTotals, source: string): string | null {
  const i = t.incomplete
  return i && i.turns > 0 ? `${tokenCount(i.tokens.total_tokens)} of it from ${count(i.turns, 'turn')} ${source} reported as incomplete` : null
}
/** The turns the agent ran on its own after a subagent woke it (Grok). */
function wakesWords(wakes: number): string {
  return wakes > 0 ? ` · ${count(wakes, 'continuation')} after ${wakes === 1 ? 'a subagent' : 'subagents'}` : ''
}
/** The runtime's own price is a valuation, not a bill; Grok prices on a plan
 *  too, and its sum holds the subagents its token count above leaves out. */
export function costNote(total: UsageTotals, source: string, family: boolean, grok: boolean): string {
  if (!total.cost) return `${source} has not reported cost.`
  if (grok && !family) return (total.subagents?.apart?.tokens.total_tokens ?? 0) > 0 ? 'Priced by Grok, subagents included, not your bill.' : 'Priced by Grok, not your bill.'
  return `Reported by ${family ? 'runtimes' : source}, not your bill. Coverage unconfirmed.`
}
function Subagents({ line }: { line: string | null }) {
  return line ? <p className="usage-note usage-subagents">{line}</p> : null
}
/** What part of a total is approximate and from how many turns (turns
 *  without a summary, 2026-12-27). Null when none. */
export function approximateTotalsLine(t: UsageTotals): string | null {
  const a = t.approximate
  if (!a || a.turns === 0) return null
  return `~${tokenCount(a.tokens.total_tokens)} of the total is summed from model calls of ${count(a.turns, 'turn')} that ended without a count`
}
function Precision({ note }: { note: string | null }) {
  return note ? <p className="usage-note usage-precision">{note}</p> : null
}
function costText(cost: ReportedCost | null): string {
  return cost ? new Intl.NumberFormat('en', { style: 'currency', currency: cost.currency }).format(cost.amount) : '—'
}
export function UsageMeter({ context, away, onClick }: { context?: ContextUsage | null; away: boolean; onClick: (trigger: HTMLButtonElement) => void }) {
  const percent = percentage(context)
  const tip = context ? `Context ${tokenCount(context.used)} / ${tokenCount(context.size)} (${percent}%). Last reported ${age(context.observed_at)}${away ? ' · host unreachable' : ''}` : 'Context not reported yet. Open Usage.'
  return <button className={'usage-meter-button' + (away || stale(context) ? ' is-stale' : '')} type="button" aria-label={tip} title={tip} onClick={e => onClick(e.currentTarget)}>
    <span className="usage-meter-word">Context</span>{' '}
    <span>{percent == null ? '—' : `${percent}%${stale(context) ? ` · ${age(context!.observed_at).replace(' ago', '')}` : ''}`}</span>
  </button>
}

function Breakdown({ tokens }: { tokens: TokenUsage }) {
  const input = tokens.input_tokens + (tokens.cache_read_tokens ?? 0) + (tokens.cache_write_tokens ?? 0)
  const known = tokens.cache_read_tokens != null && tokens.cache_write_tokens != null
  const cells = [
    ['Input', tokens.input_tokens, 'input', 'Not read from cache'],
    ['Cache read', tokens.cache_read_tokens, 'read', 'Input served from cache'],
    ['Cache write', tokens.cache_write_tokens, 'write', 'Input written to cache'],
    ['Output', tokens.output_tokens, 'output', 'Generated tokens'],
  ] as const
  return <>
    {known && input > 0 && <div className="usage-input-bar" aria-hidden="true">{cells.slice(0, 3).map(([name, value, cls]) => <span key={name} className={cls} style={{ width: `${(value ?? 0) / input * 100}%` }} />)}</div>}
    <dl className="usage-token-grid">{cells.map(([name, value, cls, hint]) => <div key={name}><dt><span className={'usage-dot ' + cls} />{name}</dt><dd title={value == null ? 'Not reported by this runtime' : `${value.toLocaleString()} · ${hint}`}>{tokenCount(value)}</dd></div>)}</dl>
    {known && input > 0 ? <p className="usage-note">{Math.round(tokens.cache_read_tokens! / input * 100)}% of input tokens came from cache</p> : <p className="usage-note">Some cache token counts were not reported.</p>}
  </>
}
function Totals({ title, total, source, family, subtitle, grok = false }: { title: string; total: UsageTotals; source: string; family?: boolean; subtitle?: string; grok?: boolean }) {
  const incomplete = incompleteLine(total, family ? 'the runtimes' : source)
  return <section className="usage-total" aria-label={title}>
    <div className="usage-row"><h4>{title}</h4><span className="usage-note">{subtitle ?? (total.since ? `since ${new Date(total.since).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}` : 'No data yet')}</span></div>
    <dl className="usage-totals-grid">
      <dt>Tokens</dt><dd><span className="usage-number">{total.tokens && total.partial ? '≥ ' : ''}{tokenCount(total.tokens?.total_tokens)}</span><span className="usage-note">Main loop · {total.reported_turns} of {total.turns} completed turns{wakesWords(total.wakes)}{total.approximate && total.approximate.turns > 0 ? ` · ${total.approximate.turns} approximate` : ''}</span></dd>
      <dt>Cost</dt><dd><span className="usage-number">{family && total.cost ? '≥ ' : ''}{costText(total.cost)}</span><span className="usage-note">{costNote(total, source, !!family, grok)}</span></dd>
    </dl>
    <Subagents line={subagentTotalsLine(total.subagents, grok)} />
    <Precision note={incomplete} />
    <Precision note={approximateTotalsLine(total)} />
    {total.partial && <p className="usage-coverage">Token totals include reported turns only. Earlier or interrupted turns may be missing.</p>}
    {!family && total.models.length > 0 && <details className="usage-models"><summary>By model</summary>
      <dl>{total.models.map(m => <div key={m.model}><dt><bdi title={m.model}>{m.model}</bdi></dt><dd>{tokenCount(m.tokens.total_tokens)}</dd></div>)}</dl>
      <p className="usage-note">{source === 'Claude' ? 'Full accounting can include native subagents, compaction and helper calls, so these rows can exceed the main-loop total.' : 'Model attribution is reported by the runtime; earlier model switches may not be split out.'}</p>
    </details>}
  </section>
}

export default function UsagePanel({ state, away, compact, compacting, onCompact }: {
  state: SessionUsageState; away: boolean; compact?: boolean; compacting?: boolean; onCompact?: () => void
}) {
  const radioName = useId()
  const u = state.data
  if (!u) return <section className="usage-panel" tabIndex={-1}><p className="usage-note">{state.error ? 'Usage is unavailable. It will be retried automatically.' : 'Waiting for usage observations…'}</p></section>
  const source = agentLabel(u.source)
  const grok = u.source === 'grok'
  const context = u.context
  const percent = percentage(context)
  const options: [CacheRetention, string][] = [['inherit', 'Inherit'], ['5m', '5 min'], ['1h', '1 hour']]
  return <section className="usage-panel" tabIndex={-1}>
    <p className="usage-source">Reported by <bdi>{source}</bdi></p>
    {state.error && <p className="usage-coverage" role="alert">{state.error} Showing the last observations.</p>}
    <div className="usage-context">
      <div className="usage-row"><h4>Context</h4><span className="usage-number">{tokenCount(context?.used)} / {tokenCount(context?.size)}</span>{percent != null && <span className="usage-note">{percent}%</span>}</div>
      <div className={'usage-context-track' + (away || stale(context) ? ' is-stale' : '')} role="meter" aria-label="Context used" aria-valuemin={0} aria-valuemax={context?.size ?? 1} aria-valuenow={context ? Math.min(context.used, context.size) : undefined} aria-valuetext={context ? `${context.used} of ${context.size} tokens, reported ${age(context.observed_at)}` : 'Not reported'}>
        <span style={{ width: `${Math.min(100, percent ?? 0)}%` }} />
      </div>
      <div className="usage-row"><span className={'usage-note' + (away ? ' usage-coverage' : '')}>{context ? `Last reported ${age(context.observed_at)}${away ? ' · host unreachable' : ''}` : 'Not reported yet. Runtime window sizes may be estimates.'}</span>
        {compact && <button type="button" className="btn btn-sm" disabled={!onCompact || compacting} title="Runs /compact. Costs tokens; earlier history is replaced by a summary." onClick={onCompact}>{compacting ? 'Compacting…' : 'Compact'}</button>}
      </div>
    </div>
    <section className="usage-last-turn" aria-label="Last turn">
      <div className="usage-row"><h4>Last turn{u.last_turn ? ` · ${new Date(u.last_turn.observed_at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}${u.last_turn.outcome === 'completed' ? '' : ` · ${u.last_turn.outcome}`}` : ''}</h4>
        {u.last_turn?.usage?.precision === 'approximate' && <span className="usage-number" title="Summed from the turn's model calls">~{tokenCount(u.last_turn.usage.tokens.total_tokens)}</span>}</div>
      {u.last_turn?.usage ? <><Breakdown tokens={u.last_turn.usage.tokens} /><Precision note={precisionNote(u.last_turn.usage, source)} /><Subagents line={subagentLine(u.last_turn.usage.subagents, grok)} /></> : <p className="usage-note">{u.last_turn ? 'No token counts were reported for this turn. It is missing from the token totals.' : 'Appears when the first turn completes.'}</p>}
    </section>
    <Totals title="This session" total={u.session} source={source} grok={grok} />
    <Totals title="Family" total={u.family.totals} source="Family" family subtitle={`${u.family.truncated ? 'At least ' : ''}${u.family.sessions} ${u.family.sessions === 1 ? 'session' : 'sessions'}`} />
    <p className={u.family.totals.partial ? 'usage-coverage' : 'usage-note'}>{u.family.reporting_sessions} of {u.family.sessions} sessions reporting tokens. {u.family.cost_reporting_sessions} reporting cost.{u.family.truncated ? ' This large family is partially summarized.' : ''}</p>
    <fieldset className="usage-retention" disabled={state.saving}><legend>Prompt cache retention</legend>
      {u.retention.supported ? <><div className="usage-retention-options">{options.map(([value, label]) => <label key={value}><input type="radio" name={radioName} value={value} checked={u.retention.requested === value} onChange={() => void state.setRetention(value)} /><span>{label}</span></label>)}</div>
        <p className="usage-note">{u.retention.requested === 'inherit' ? 'Uses your Claude settings. Applies to the main conversation.' : `Requested ${u.retention.requested === '1h' ? '1 hour' : '5 min'} for the main conversation.`}
          {u.retention.requested !== u.retention.attached_request ? ' Takes effect on the next resume.' : ' This request was passed at the last attachment.'}
          {' Claude does not confirm the effective TTL.'}{u.retention.requested === '1h' ? ' One-hour cache writes cost more.' : ''}</p></> : <p className="usage-note">Not available for {source} on this host.</p>}
      {!u.retention.supported && u.retention.requested !== 'inherit' && <button type="button" className="btn btn-sm" onClick={() => void state.setRetention('inherit')}>Use runtime default</button>}
    </fieldset>
  </section>
}
