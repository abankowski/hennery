import { fireEvent, render, screen } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import type { Item, PageTurn } from '../generated/view'
import { HistoryHead, LimitCard, TurnStrip, count, duration, promptText, stripOf } from './History'

const start = { id: 'u1', version: 1, ts: '2026-10-02T05:10:00.000Z', turn_id: 't1', kind: 'user_turn', content: [{ type: 'text', text: 'Address the review comments on #854 and get CI green. Keep the public API as it is. And more words than fit in a strip of ordinary width, surely, with   spaces, and then some more words still, to be sure.' }, { type: 'image', mimeType: 'image/png', sha256: 'x' }] } as Item
const turn: PageTurn = { group_id: 't1', entry: 1, text: 'From the page', started_at: '2026-10-02T05:10:00.000Z', entries_before: 2310, entries: 4310 }

describe('history words', () => {
  it('counts with thousands separators', () => {
    expect(count(2310)).toBe('2,310')
    expect(count(5)).toBe('5')
  })
  it('says how long in hours and minutes', () => {
    expect(duration(7 * 3_600_000 + 24 * 60_000 + 30_000)).toBe('7 h 24 min')
    expect(duration(41 * 60_000)).toBe('41 min')
    expect(duration(2 * 3_600_000)).toBe('2 h')
    expect(duration(20_000)).toBe('under a minute')
    expect(duration(-5)).toBe('under a minute')
  })
  it('clips a prompt’s text for the strip, from its text blocks only', () => {
    const text = promptText(start)
    expect(text.startsWith('Address the review comments on #854')).toBe(true)
    expect(text.length).toBeLessThanOrEqual(160)
    expect(text.endsWith('…')).toBe(true)
    expect(text).not.toContain('   ')
    expect(promptText({ ...start, kind: 'message', text: 'x' } as Item)).toBe('')
  })
  it('the strip comes from the loaded start, else from what the page knows of the turn', () => {
    expect(stripOf(start, turn, undefined)).toMatchObject({ startedAt: start.ts, endedAt: undefined })
    expect(stripOf(start, turn, '2026-10-02T12:34:00.000Z')?.endedAt).toBe('2026-10-02T12:34:00.000Z')
    expect(stripOf(undefined, turn, undefined)).toMatchObject({ text: 'From the page', startedAt: turn.started_at })
    expect(stripOf(undefined, { ...turn, ended_at: '2026-10-02T06:00:00.000Z' }, undefined)?.endedAt).toBe('2026-10-02T06:00:00.000Z')
    // The preamble (no prompt) has no strip.
    expect(stripOf(undefined, { ...turn, entry: undefined }, undefined)).toBeNull()
    expect(stripOf(undefined, undefined, undefined)).toBeNull()
  })
})

describe('TurnStrip', () => {
  it('shows the message, when it started and how long it has run, and goes there on a click', () => {
    const onJump = vi.fn()
    const now = Date.parse('2026-10-02T12:34:00.000Z')
    render(<TurnStrip strip={{ text: 'Do the thing', startedAt: '2026-10-02T05:10:00.000Z' }} now={now} onJump={onJump} />)
    const button = screen.getByRole('button', { name: /Do the thing/ })
    expect(button).toHaveTextContent(/, 7 h 24 min$/)
    fireEvent.click(button)
    expect(onJump).toHaveBeenCalledTimes(1)
  })
})

describe('LimitCard', () => {
  const card = (running: boolean, hidden = 2310) => render(<LimitCard limit={2000} hidden={hidden} hatName="Acme" hatId="acme" running={running} onLoadAnyway={() => {}} />)
  it('names the limit and the hat, and says the agent keeps working for a running turn', () => {
    card(true)
    const region = screen.getByRole('region', { name: 'History limit reached' })
    expect(region).toHaveTextContent('Limit reached: 2,000 entries per turn in Acme')
    expect(region).toHaveTextContent('2,310 older entries of this turn are saved but not loaded. The agent keeps working, and new entries still appear below.')
    expect(screen.getByRole('button', { name: 'Load them anyway' })).toBeInTheDocument()
    expect(screen.getByRole('link', { name: 'Change the limit' })).toHaveAttribute('href', '/settings/hats/acme')
  })
  it('a finished turn’s card ends at “not loaded”', () => {
    card(false, 1)
    expect(screen.getByText(/^1 older entry of this turn is saved but not loaded\.$/)).toBeInTheDocument()
  })
})

describe('HistoryHead', () => {
  const noop = () => {}
  it('the button, busy with the skeleton while loading', () => {
    const onLoadOlder = vi.fn()
    const { rerender } = render(<HistoryHead state={{ kind: 'older', loading: false }} onLoadOlder={onLoadOlder} onRetry={noop} onStopJump={noop} />)
    fireEvent.click(screen.getByRole('button', { name: 'Load older entries' }))
    expect(onLoadOlder).toHaveBeenCalledTimes(1)
    expect(screen.queryByRole('status')).toBeNull()
    rerender(<HistoryHead state={{ kind: 'older', loading: true }} onLoadOlder={onLoadOlder} onRetry={noop} onStopJump={noop} />)
    const busy = screen.getByRole('button', { name: 'Loading…' })
    expect(busy).toHaveAttribute('aria-busy', 'true')
    fireEvent.click(busy)
    expect(onLoadOlder).toHaveBeenCalledTimes(1)
    expect(screen.getByRole('status', { name: 'Loading older entries' })).toBeInTheDocument()
  })
  it('the error, the jump and the start', () => {
    const onRetry = vi.fn(), onStopJump = vi.fn()
    const { rerender } = render(<HistoryHead state={{ kind: 'error' }} onLoadOlder={noop} onRetry={onRetry} onStopJump={onStopJump} />)
    expect(screen.getByRole('alert')).toHaveTextContent('Could not load older entries.')
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
    expect(onRetry).toHaveBeenCalledTimes(1)
    rerender(<HistoryHead state={{ kind: 'jump', jump: { target: 10, loaded: 1000, total: 2500 } }} onLoadOlder={noop} onRetry={onRetry} onStopJump={onStopJump} />)
    expect(screen.getByRole('status')).toHaveTextContent('Loading 1,000 of 2,500 entries…')
    fireEvent.click(screen.getByRole('button', { name: 'Stop' }))
    expect(onStopJump).toHaveBeenCalledTimes(1)
    rerender(<HistoryHead state={{ kind: 'start', startedAt: '2026-12-21T18:04:00.000Z' }} onLoadOlder={noop} onRetry={onRetry} onStopJump={onStopJump} />)
    expect(screen.getByText(/^Session started, .*21/)).toBeInTheDocument()
    rerender(<HistoryHead state={{ kind: 'none' }} onLoadOlder={noop} onRetry={onRetry} onStopJump={onStopJump} />)
    expect(document.body.textContent).toBe('')
  })
})
