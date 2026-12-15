import { render, screen } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import type { Item } from '../../generated/view'
import { ItemView } from '../Transcript'

const env = { sessionId: 'root', agent: 'Codex' }
function show(body: Record<string, unknown>) {
  return render(<ItemView item={{ id: 'native', version: 1, ts: '2026-12-14T00:00:00Z', ...body } as unknown as Item} env={env} />)
}

describe('native ACP cards', () => {
  it('shows an idle child without inventing completion or a session link', () => {
    const { container } = show({ kind: 'subagent', session_id: 'native/child', title: 'Research', description: '**Plan** <script>x</script>', state: { state: 'idle', background_active: 0 } })
    expect(container.querySelector('details')?.open).toBe(false)
    expect(container.querySelector('summary')).toHaveTextContent('Research')
    expect(container.querySelector('summary')).toHaveTextContent('Idle')
    expect(container.textContent).not.toContain('Completed')
    expect(container.querySelector('strong')).toHaveTextContent('Plan')
    expect(container.querySelector('script, a')).toBeNull()
    expect(container.querySelector('bdi')).toHaveTextContent('native/child')
  })

  it.each([undefined, null, {}, { state: 3 }])('does not turn unreported or malformed state %s into idle', state => {
    const { container } = show({ kind: 'subagent', session_id: 'x', state })
    expect(container.querySelector('summary')).toHaveTextContent('State unreported')
    expect(container.querySelector('summary')).not.toHaveTextContent('Idle')
  })

  it('shows a running child state', () => {
    const { container } = show({ kind: 'subagent', session_id: 'running', state: { state: 'running' } })
    expect(container.querySelector('summary')).toHaveTextContent('Running')
  })

  it.each([
    [{ state: 'requires_action' }, 'Waiting on input', 'var(--st-wait)'],
    [{ state: 'idle', background_active: 2 }, 'Background', 'var(--st-background-fg)'],
  ])('labels concrete child activity %s', (state, label, colour) => {
    const { container } = show({ kind: 'subagent', session_id: 'activity', state })
    expect(container.querySelector('.native-event-status')).toHaveTextContent(label)
    expect((container.querySelector('.native-event-status') as HTMLElement).style.color).toBe(colour)
  })

  it('keeps future child state and stop reason as text', () => {
    const { container } = show({ kind: 'subagent', session_id: 'x', state: { state: 'constructor', stop_reason: '<b>future</b>', background_active: 2 } })
    expect(container.querySelector('summary')).toHaveTextContent('constructor')
    expect(container.textContent).toContain('<b>future</b>')
    expect(container.textContent).toContain('2 background tasks')
    expect(container.querySelector('b')).toBeNull()
  })

  it.each([undefined, null])('identifies metadata-only inter-session messages separately from root replies (%s)', content => {
    const { container } = show({ kind: 'session_message', message_id: 'm1', sender_session_id: 'sender', recipient_session_id: 'recipient', content })
    expect(container.querySelector('details')?.open).toBe(false)
    expect(container.querySelector('summary')).toHaveTextContent('Message between sessions')
    expect(screen.getByText('Content unreported')).toBeInTheDocument()
    expect(container.textContent).not.toContain('Codex')
    expect(container.querySelector('a')).toBeNull()
    expect(container.textContent).toContain('m1')
  })

  it('reuses safe content rendering and preserves unknown blocks', () => {
    const { container } = show({ kind: 'session_message', message_id: 'm2', sender_message_id: 's1', recipient_message_id: 'r1', content: [{ type: 'text', text: '<b>hello</b>' }, { type: 'future', value: '<script>x</script>' }] })
    expect(container.textContent).toContain('<b>hello</b>')
    expect(container.textContent).toContain('"future"')
    expect(container.querySelector('b, script')).toBeNull()
    expect(container.textContent).toContain('s1')
    expect(container.textContent).toContain('r1')
  })

  it('keeps malformed content diagnosable without crashing', () => {
    const { container } = show({ kind: 'session_message', message_id: 'bad', content: [null, { type: 'text', text: { unexpected: true } }] })
    expect(container.textContent).toContain('null')
    expect(container.textContent).toContain('unexpected')
  })

  it('distinguishes explicitly empty content from unreported content', () => {
    show({ kind: 'session_message', message_id: 'empty', content: [] })
    expect(screen.getByText('No content')).toBeInTheDocument()
    expect(screen.queryByText('Content unreported')).toBeNull()
  })
})
