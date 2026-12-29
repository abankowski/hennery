import { render, screen } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import type { Item } from '../generated/view'
import Transcript, { groupToolCallRuns, subagentLabels } from './Transcript'
import type { ItemEnv } from './items/types'

const env: ItemEnv = { sessionId: 's1', agent: 'Grok' }
const TS = '2026-12-27T10:00:00.000Z'

function message(id: string, text: string, subagent?: string): Item {
  return { id, version: 1, first_event_id: 1, ts: TS, turn_id: 't1', kind: 'message', text, subagent } as Item
}
function tool(id: string, subagent?: string): Item {
  return { id, version: 1, first_event_id: 1, ts: TS, turn_id: 't1', kind: 'tool_call', tool_call_id: id, title: id, status: 'completed', subagent } as Item
}
function subagent(sessionId: string, title?: string): Item {
  return { id: `sub-${sessionId}`, version: 1, first_event_id: 1, ts: TS, turn_id: 't1', kind: 'subagent', session_id: sessionId, title, state: { state: 'running' } } as Item
}

describe('subagentLabels', () => {
  it('names a child by the title of its subagent entry, else Subagent', () => {
    const labels = subagentLabels([subagent('a', 'Scout'), message('m1', 'hi', 'a'), message('m2', 'ho', 'b')])
    expect(labels.get('a')).toBe('Scout')
    expect(labels.get('b')).toBe('Subagent')
  })

  it('numbers two children that share a title, in the order they first appeared', () => {
    const labels = subagentLabels([subagent('a', 'Scout'), subagent('b', 'Scout'), message('m', 'x', 'c')])
    expect(labels.get('a')).toBe('Scout 1')
    expect(labels.get('b')).toBe('Scout 2')
    expect(labels.get('c')).toBe('Subagent')
  })

  it('ignores a blank title', () => {
    expect(subagentLabels([subagent('a', '  ')]).get('a')).toBe('Subagent')
  })

  it('never gives two children the same label, even when a title already ends in a number', () => {
    const labels = subagentLabels([subagent('a', 'Scout'), subagent('b', 'Scout'), subagent('c', 'Scout 1')])
    const all = ['a', 'b', 'c'].map(id => labels.get(id))
    expect(new Set(all).size).toBe(3)
    expect(labels.get('c')).toBe('Scout 1')
    expect(labels.get('a')).toMatch(/^Scout \d+$/)
    expect(labels.get('b')).toMatch(/^Scout \d+$/)
  })
})

describe('groupToolCallRuns with subagents', () => {
  it("does not join a child's tool call with the root's, nor two children's", () => {
    const items = [tool('r1'), tool('c1', 'a'), tool('c2', 'a'), tool('d1', 'b')]
    expect(groupToolCallRuns(items)).toEqual([[items[0]], [items[1], items[2]], [items[3]]])
  })
})

describe('Transcript labels a subagent\'s entries', () => {
  it('puts a chip with the subagent\'s title above each of its entries and none above the root\'s', () => {
    const items = [subagent('a', 'Scout'), message('root', 'Root reply'), message('child', 'Child words', 'a'), tool('c1', 'a')]
    const { container } = render(<Transcript items={items} env={env} />)
    const chips = container.querySelectorAll('.subagent-tag')
    expect(chips).toHaveLength(2)
    for (const chip of chips) expect(chip.textContent).toBe('Scout')
    const rootEntry = container.querySelector('.entry[data-item-id="root"]')!
    expect(rootEntry.querySelector('.subagent-tag')).toBeNull()
    expect(rootEntry.classList.contains('entry-subagent')).toBe(false)
    const childEntry = container.querySelector('.entry[data-item-id="child"]')!
    expect(childEntry.getAttribute('data-subagent')).toBe('a')
    expect(childEntry.classList.contains('entry-subagent')).toBe(true)
    expect(screen.getByText('Child words')).toBeInTheDocument()
  })

  it('keeps the number of a numbered label in its own part of the chip, so a long title cannot hide it', () => {
    const long = 'A very long subagent title that overflows the chip on a phone'
    const items = [subagent('a', long), subagent('b', long), message('m', 'x', 'a')]
    const { container } = render(<Transcript items={items} env={env} />)
    const chip = container.querySelector('.subagent-tag')!
    expect(chip.querySelector('.subagent-tag-title')?.textContent).toBe(long)
    expect(chip.querySelector('.subagent-tag-n')?.textContent).toBe('1')
  })

  it('labels a subagent\'s notice as the subagent\'s, and the root\'s not at all', () => {
    const notice = (id: string, text: string, of?: string) =>
      ({ id, version: 1, first_event_id: 1, ts: TS, turn_id: 't1', kind: 'marker', marker: 'notice', reason: 'error', text, subagent: of }) as Item
    render(<Transcript items={[subagent('a', 'Scout'), notice('n1', 'Child limit', 'a'), notice('n2', 'Root limit')]} env={env} />)
    const entry = (text: string) => screen.getByText(text).closest('.entry')!
    expect(entry('Child limit').querySelector('.subagent-tag')?.textContent).toBe('Scout')
    expect(entry('Root limit').querySelector('.subagent-tag')).toBeNull()
  })

  it('reads Subagent when the child has no entry of its own', () => {
    const { container } = render(<Transcript items={[message('child', 'Words', 'ghost')]} env={env} />)
    expect(container.querySelector('.subagent-tag')?.textContent).toBe('Subagent')
  })
})
