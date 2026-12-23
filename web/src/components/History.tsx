// The transcript's history furniture (redesign 2026-12 §5.1): what stands
// above the oldest row loaded, the strip that names the turn at the top of
// the view, and the pill that goes back to the end.
//
// - `HistoryHead`: a real "Load older entries" button (the keyboard's and
//   the screen reader's way up; scrolling does the same), with the skeleton
//   under it while a page loads; "Could not load older entries." with "Try
//   again" after a failure (nothing retries by itself); the limit card when
//   the hat's limit stops the loading; a jump's progress with "Stop"; and,
//   at the start of the session, when it started.
// - `TurnStrip`: the message that started the turn at the top of the view,
//   when it is out of view, with the turn's start time and how long it has
//   run; a click goes to that message, loading what lies between.
// - `LatestPill`: "Latest, N new entries", for a reader who is not at the
//   end while new entries come.
import type { ReactNode } from 'react'
import { Icon } from './ui'
import { Link } from '../router'
import { Text, visible } from '../lib/text'
import { clockTime } from '../lib/time'
import type { Item, PageTurn } from '../generated/view'
import type { Jump } from '../store/useSessionItems'

/** How many: `2,310`. */
export function count(n: number): string {
  return n.toLocaleString('en-US')
}

/** How long, in words: `7 h 24 min`, `41 min`, `under a minute`. */
export function duration(ms: number): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000)
  if (minutes < 1) return 'under a minute'
  const hours = Math.floor(minutes / 60)
  if (hours < 1) return `${minutes} min`
  const rest = minutes % 60
  return rest ? `${hours} h ${rest} min` : `${hours} h`
}

/** `21 December, 18:04`. */
let dayFormat: Intl.DateTimeFormat | undefined
export function dayAndTime(iso: string): string {
  const d = new Date(iso)
  if (isNaN(d.getTime())) return ''
  dayFormat ??= new Intl.DateTimeFormat([], { day: 'numeric', month: 'long' })
  return `${dayFormat.format(d)}, ${clockTime(iso)}`
}

/** The start of a prompt's text, for the strip: its text blocks, clipped. */
export function promptText(item: Item, max = 160): string {
  if (item.kind !== 'user_turn') return ''
  const text = item.content.flatMap(block => (block.type === 'text' ? [block.text] : [])).join(' ').replace(/\s+/g, ' ').trim()
  return text.length > max ? `${text.slice(0, max - 1).trimEnd()}…` : text
}

export interface LimitCardProps {
  /** The hat's limit of entries per turn. */
  limit: number
  /** Entries of the turn above the oldest shown: not loaded, or loaded and
   *  held behind the card. */
  hidden: number
  /** The hidden entries are all of the turn over the limit: none of an
   *  earlier turn is among them. */
  ofTurn?: boolean
  hatName: string
  hatId?: string
  /** The turn is still running: new entries keep coming below. */
  running: boolean
  onLoadAnyway: () => void
}

export function LimitCard({ limit, hidden, ofTurn = true, hatName, hatId, running, onLoadAnyway }: LimitCardProps) {
  return (
    <section className="history-limit" aria-label="History limit reached">
      <Icon name="clock" size={20} />
      <div>
        <strong>Limit reached: {count(limit)} entries per turn in <bdi>{visible(hatName)}</bdi></strong>
        <p>{count(hidden)} older {hidden === 1 ? 'entry' : 'entries'}{ofTurn ? ' of this turn' : ''} {hidden === 1 ? 'is' : 'are'} saved but not loaded.{running && ' The agent keeps working, and new entries still appear below.'}</p>
        <div className="history-limit-actions">
          <button type="button" className="btn btn-secondary btn-sm" onClick={onLoadAnyway}>Load them anyway</button>
          {hatId && <Link to={`/settings/hats/${encodeURIComponent(hatId)}`} className="btn btn-ghost btn-sm">Change the limit</Link>}
        </div>
      </div>
    </section>
  )
}

export type HistoryHeadState =
  /** Nothing above: the session's start. */
  | { kind: 'start'; startedAt: string }
  /** Older entries (or rows held) above: the button, loading or not. */
  | { kind: 'older'; loading: boolean }
  | { kind: 'error' }
  | { kind: 'limit'; card: LimitCardProps }
  | { kind: 'jump'; jump: Jump }
  | { kind: 'none' }

export interface HistoryHeadProps {
  state: HistoryHeadState
  onLoadOlder: () => void
  onRetry: () => void
  onStopJump: () => void
}

/** The skeleton under the button while a page loads (the design's lines). */
function Skeleton() {
  return (
    <div className="history-skeleton" role="status" aria-label="Loading older entries">
      <i style={{ width: '82%' }} /><i style={{ width: '56%' }} /><b /><i style={{ width: '74%' }} />
    </div>
  )
}

export function HistoryHead({ state, onLoadOlder, onRetry, onStopJump }: HistoryHeadProps) {
  let body: ReactNode
  switch (state.kind) {
    case 'none':
      return null
    case 'start':
      body = <p className="history-start">Session started, {dayAndTime(state.startedAt)}</p>
      break
    case 'older':
      // The button stays mounted while the page loads, so the focus it has
      // from the keyboard is not lost; `aria-busy` tells the state.
      body = <>
        <div className="load-older">
          <button type="button" className="btn btn-ghost" aria-busy={state.loading || undefined} onClick={() => { if (!state.loading) onLoadOlder() }}>
            {state.loading ? 'Loading…' : 'Load older entries'}
          </button>
        </div>
        {state.loading && <Skeleton />}
      </>
      break
    case 'error':
      body = (
        <div className="history-error" role="alert">
          <span><Icon name="exclamation-circle" size={16} />Could not load older entries.</span>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onRetry}>Try again</button>
        </div>
      )
      break
    case 'limit':
      body = <LimitCard {...state.card} />
      break
    case 'jump':
      body = (
        <div className="history-jump" role="status">
          <span>Loading {count(Math.min(state.jump.loaded, state.jump.total))} of {count(state.jump.total)} entries…</span>
          <button type="button" className="btn btn-secondary btn-sm" onClick={onStopJump}>Stop</button>
        </div>
      )
      break
  }
  return <div className="history-head">{body}</div>
}

export interface Strip {
  /** The start of the prompt that started the turn. */
  text: string
  startedAt: string
  /** When it ended, when it has; else it is running, till now. */
  endedAt?: string
}

/** The turn at the top of the view, from its loaded start message, or
 *  from what the page knows of the first turn when its start is not
 *  loaded (`PageTurn`). */
export function stripOf(start: Item | undefined, turn: PageTurn | undefined, endedAt: string | undefined): Strip | null {
  if (start) return { text: promptText(start), startedAt: start.ts, endedAt }
  if (turn && turn.entry !== undefined) return { text: turn.text, startedAt: turn.started_at, endedAt: turn.ended_at ?? endedAt }
  return null
}

export function TurnStrip({ strip, now, onJump }: { strip: Strip; now: number; onJump: () => void }) {
  const started = Date.parse(strip.startedAt)
  const ended = strip.endedAt ? Date.parse(strip.endedAt) : now
  const ran = isNaN(started) || isNaN(ended) ? '' : duration(ended - started)
  return (
    <div className="turn-strip">
      <button type="button" className="turn-strip-button" title="Go to your message" onClick={onJump}>
        <Icon name="chat-bubble-left" size={16} />
        <span className="turn-strip-text"><Text>{strip.text || 'Your message'}</Text></span>
        <span className="turn-strip-when">{clockTime(strip.startedAt)}{ran && `, ${ran}`}</span>
        <Icon name="chevron-up" size={16} />
      </button>
    </div>
  )
}

export function LatestPill({ fresh, onClick }: { fresh: number; onClick: () => void }) {
  const word = fresh === 1 ? 'entry' : 'entries'
  // The name says the whole of it; a phone shows "Latest 6 new" (the board).
  return (
    <button type="button" className="latest-pill" onClick={onClick} aria-label={`Latest ${count(fresh)} new ${word}`}>
      <Icon name="chevron-down" size={16} />Latest<span>{count(fresh)} new<span className="latest-pill-word"> {word}</span></span>
    </button>
  )
}
