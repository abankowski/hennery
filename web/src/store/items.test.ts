import { describe, expect, it } from 'vitest'
import type { EntryPage, Item, ItemPage, PageTurn } from '../generated/view'
import { ASIDE_MAX, EMPTY_ITEMS, beforeTurnOf, isEntryPage, isItem, itemsReducer, type ItemsState } from './items'

function message(id: string, turn: string | undefined, version = 1, ts = '2026-10-02T10:00:00.000Z', first_event_id = version): Item {
  return { id, version, first_event_id, ts, ...(turn === undefined ? {} : { turn_id: turn }), kind: 'message', text: id } as Item
}

function page(items: Item[], older = false, revision = 10): ItemPage {
  return { items, older, epoch: 'e1', revision }
}

const ids = (state: ItemsState) => state.items.map((item) => item.id)

function loaded(items: Item[], older = false): ItemsState {
  return itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: page(items, older) })
}

describe('itemsReducer', () => {
  it('keeps the newest cross-turn entity and pages by an explicit boundary', () => {
    const state = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: {
      ...page([message('entity', 'old', 1), message('entity', 'old', 8)], true),
      before_turn: 'selected-page-group',
    } })
    expect(state.items).toHaveLength(1)
    expect(state.items[0].version).toBe(8)
    expect(beforeTurnOf(state)).toBe('selected-page-group')
  })
  it('pins an older linked question, fences HTTP/SSE in both orders and deduplicates paging', () => {
    const question = (version: number) => ({ ...message('question:p', 'old', version, '2020-01-01T00:00:00Z', 5), kind: 'question' } as Item)
    let state = loaded([message('tail', 'new', 1, '2026-10-02T10:00:00.000Z', 100)], true)
    state = itemsReducer(state, { type: 'pin', item: question(10) })
    state = itemsReducer(state, { type: 'upsert', item: question(12) })
    state = itemsReducer(state, { type: 'pin', item: question(11) })
    expect(state.pinned).toHaveLength(1)
    expect(state.pinned[0].version).toBe(12)
    state = itemsReducer(state, { type: 'pin', item: question(14) })
    state = itemsReducer(state, { type: 'upsert', item: question(13) })
    expect(state.pinned[0].version).toBe(14)
    // The question's page: the first entry of it. The newer version held
    // stays, with the page's entry.
    state = itemsReducer(state, { type: 'prepended', page: page([{ ...question(11), entry: 7 }], false) })
    expect(state.pinned).toEqual([])
    expect(state.aside).toEqual([])
    expect(state.items.filter(i => i.id === 'question:p')).toHaveLength(1)
    expect(state.items[0].version).toBe(14)
    expect(state.items[0].entry).toBe(7)
  })
  it('takes a first page whole, with its anchor', () => {
    const state = loaded([message('a', 't1'), message('b', 't2')], true)
    expect(ids(state)).toEqual(['a', 'b'])
    expect(state).toMatchObject({ older: true, epoch: 'e1', revision: 10 })
  })

  it('a resync page replaces everything, older pages included', () => {
    let state = loaded([message('c', 't3')], true)
    state = itemsReducer(state, { type: 'prepended', page: page([message('a', 't1')], false) })
    state = itemsReducer(state, {
      type: 'loaded',
      page: { items: [message('x', 't9')], older: true, epoch: 'e2', revision: 99 },
    })
    expect(ids(state)).toEqual(['x'])
    expect(state).toMatchObject({ older: true, epoch: 'e2', revision: 99 })
  })

  it('replaces an item in place by a version at least the one held', () => {
    let state = loaded([message('a', 't1', 5), message('b', 't1', 5)])
    const newer = { ...message('a', 't1', 7), text: 'new' } as Item
    state = itemsReducer(state, { type: 'upsert', item: newer })
    expect(ids(state)).toEqual(['a', 'b'])
    expect(state.items[0]).toBe(newer)
    const same = { ...message('a', 't1', 7), text: 'again' } as Item
    state = itemsReducer(state, { type: 'upsert', item: same })
    expect(state.items[0]).toBe(same)
  })

  it('keeps a question’s verdict delivered when a later version says not delivered', () => {
    const q = (version: number, patch: object) =>
      ({ id: 'q', version, first_event_id: 1, ts: '2026-10-02T10:00:00.000Z', turn_id: 't1', kind: 'question', pending_id: 'p', question_kind: 'permission', request: { type: 'permission', options: [] }, state: 'open', answered: true, answerable: false, ...patch }) as Item
    let state = loaded([q(1, { delivered: true })])
    state = itemsReducer(state, { type: 'upsert', item: q(2, { delivered: false, state: 'cancelled', reason: 'turn_cancelled' }) })
    expect(state.items[0]).toMatchObject({ version: 2, delivered: true, state: 'cancelled', answerable: false })
  })

  it('never goes back to an older version', () => {
    const state = loaded([message('a', 't1', 5)])
    const after = itemsReducer(state, { type: 'upsert', item: message('a', 't1', 4) })
    expect(after).toBe(state)
  })

  it('a new id of a loaded group goes at that group’s end', () => {
    let state = loaded([message('a', 't1'), message('b', 't1'), message('c', 't2')])
    state = itemsReducer(state, { type: 'upsert', item: message('n', 't1') })
    expect(ids(state)).toEqual(['a', 'b', 'n', 'c'])
  })

  it('the start group (no turn) is a group too', () => {
    let state = loaded([message('a', undefined), message('b', 't1')])
    state = itemsReducer(state, { type: 'upsert', item: message('n', undefined) })
    expect(ids(state)).toEqual(['a', 'n', 'b'])
  })

  it('a new group with nothing older left goes at the end', () => {
    let state = loaded([message('a', 't1')], false)
    state = itemsReducer(state, { type: 'upsert', item: message('n', 't2', 1, '2000-01-01T00:00:00.000Z') })
    expect(ids(state)).toEqual(['a', 'n'])
  })

  it('a new group newer than the first loaded item goes at the end, older groups or not', () => {
    let state = loaded([message('a', 't5', 1, '2026-10-02T10:00:00.000Z')], true)
    state = itemsReducer(state, { type: 'upsert', item: message('n', 't6', 1, '2026-10-02T10:00:00.000Z') })
    expect(ids(state)).toEqual(['a', 'n'])
  })

  it('keeps an item of a turn not loaded aside, the newest version, till its page comes', () => {
    let state = loaded([message('a', 't5', 1, '2026-10-02T10:00:00.000Z', 100)], true)
    state = itemsReducer(state, { type: 'upsert', item: message('old', 't1', 1, '2026-10-01T10:00:00.000Z', 1) })
    expect(ids(state)).toEqual(['a'])
    expect(state.aside.map(i => i.id)).toEqual(['old'])
    state = itemsReducer(state, { type: 'upsert', item: message('old', 't1', 3, '2026-10-01T10:00:00.000Z', 1) })
    state = itemsReducer(state, { type: 'upsert', item: message('old', 't1', 2, '2026-10-01T10:00:00.000Z', 1) })
    expect(state.aside.map(i => [i.id, i.version])).toEqual([['old', 3]])
    state = itemsReducer(state, { type: 'prepended', page: page([message('old', 't1', 2, '2026-10-01T10:00:00.000Z', 1)], false) })
    expect(ids(state)).toEqual(['old', 'a'])
    expect(state.items[0].version).toBe(3)
    expect(state.aside).toEqual([])
  })

  it('orders by the event that made an item, never by its time', () => {
    const same = '2026-10-02T10:00:00.000Z'
    let state = loaded([message('a', 't5', 1, same, 100)], true)
    // The same time as the first held, an earlier event: from above.
    state = itemsReducer(state, { type: 'upsert', item: message('n', 't1', 1, same, 50) })
    expect(ids(state)).toEqual(['a'])
    expect(state.aside.map(i => i.id)).toEqual(['n'])
    // A later event, whatever its time says: at the end.
    state = itemsReducer(state, { type: 'upsert', item: message('m', 't6', 1, 'not a time', 150) })
    expect(ids(state)).toEqual(['a', 'm'])
    state = itemsReducer(state, { type: 'upsert', item: message('o', 't7', 1, '2000-01-01T00:00:00.000Z', 160) })
    expect(ids(state)).toEqual(['a', 'm', 'o'])
  })

  it('past ASIDE_MAX items aside the oldest goes, counted', () => {
    let state = loaded([message('a', 't5', 1, '2026-10-02T10:00:00.000Z', 1000)], true)
    for (let i = 1; i <= ASIDE_MAX + 1; i++) state = itemsReducer(state, { type: 'upsert', item: message(`x${i}`, 't1', 1, '2026-10-02T10:00:00.000Z', i) })
    expect(state.aside).toHaveLength(ASIDE_MAX)
    expect(state.aside[0].id).toBe('x2')
    expect(state.asideDropped).toBe(1)
    expect(ids(state)).toEqual(['a'])
  })

  it('removes an item by id, and ignores an id not held', () => {
    let state = loaded([message('a', 't1'), message('b', 't1')])
    state = itemsReducer(state, { type: 'removed', id: 'a' })
    expect(ids(state)).toEqual(['b'])
    expect(itemsReducer(state, { type: 'removed', id: 'zzz' })).toBe(state)
  })

  it('prepends an older page, skipping ids already held', () => {
    let state = loaded([message('c', 't3'), message('d', 't3')], true)
    state = itemsReducer(state, {
      type: 'prepended',
      page: page([message('a', 't1'), message('b', 't2'), message('c', 't3', 1)], false, 3),
    })
    expect(ids(state)).toEqual(['a', 'b', 'c', 'd'])
    expect(state.older).toBe(false)
    // The anchor is the first page's.
    expect(state.revision).toBe(10)
  })

  it('takes before_turn from the first loaded item, and none at the start', () => {
    expect(beforeTurnOf(loaded([message('a', 't4'), message('b', 't5')], true))).toBe('t4')
    expect(beforeTurnOf(loaded([message('a', undefined), message('b', 't5')], true))).toBeUndefined()
    expect(beforeTurnOf(loaded([message('a', 't4')], false))).toBeUndefined()
    expect(beforeTurnOf(EMPTY_ITEMS)).toBeUndefined()
  })

  it('never crashes on a malformed item or page', () => {
    const state = loaded([message('a', 't1')])
    const bad: unknown[] = [
      null,
      42,
      'item',
      {},
      { id: 'x' },
      { id: 'x', version: '2', ts: 't', kind: 'message' },
      { id: 'x', version: 1, first_event_id: 1, ts: 't', kind: 'message', turn_id: 7 },
      { id: 1, version: 1, first_event_id: 1, ts: 't', kind: 'message' },
      { id: 'x', version: Number.NaN, ts: 't', kind: 'message' },
    ]
    for (const item of bad) {
      expect(itemsReducer(state, { type: 'upsert', item: item as Item })).toBe(state)
    }
    expect(itemsReducer(state, { type: 'loaded', page: { items: 'no' } as unknown as ItemPage })).toBe(state)
    expect(itemsReducer(state, { type: 'prepended', page: null as unknown as ItemPage })).toBe(state)
    expect(itemsReducer(state, { type: 'removed', id: undefined as unknown as string })).toBe(state)
    expect(itemsReducer(state, { type: 'nope' } as unknown as never)).toBe(state)
    // A page's bad entries are dropped, the good ones kept.
    const mixed = itemsReducer(EMPTY_ITEMS, {
      type: 'loaded',
      page: page([null, message('a', 't1'), { id: 'b' }, message('a', 't1')] as unknown as Item[]),
    })
    expect(ids(mixed)).toEqual(['a'])
  })

  it('isItem accepts every kind the server sends', () => {
    for (const kind of ['user_turn', 'message', 'thinking', 'tool_call', 'plan', 'question', 'marker', 'unrecognised']) {
      expect(isItem({ id: 'x', version: 1, first_event_id: 1, ts: 't', kind })).toBe(true)
    }
  })
})

// Pages by entries (redesign 2026-12 §5.1): the newest entries, each
// numbered, a cursor to the ones before, and the turn the first is in.
describe('itemsReducer by entries', () => {
  const entry = (item: Item, entry: number): Item => ({ ...item, entry })
  const turn = (group_id: string, entries_before: number, over: Partial<PageTurn> = {}): PageTurn => ({ group_id, entry: 1, text: 'Do the thing', started_at: '2026-10-02T09:00:00.000Z', entries_before, entries: entries_before + 2, ...over })
  function entryPage(items: Item[], over: Partial<EntryPage> = {}): EntryPage {
    const older = over.older ?? false
    return { items, pinned: [], revision: 10, epoch: 'e1', older, before: older ? 'cursor-1' : undefined, entries: 100, generation: 1, ...over }
  }
  const at = (id: string, n: number, ts = `2026-10-02T10:00:${String(n).padStart(2, '0')}.000Z`) => entry(message(id, 't9', 1, ts, n), n)

  it('takes a page by entries whole: the cursor, the turn, the limit and the pinned questions', () => {
    const question = { ...message('question:p', 't2'), kind: 'question', pending_id: 'p' } as Item
    const page = entryPage([at('a', 50), at('b', 51)], { older: true, before: 'c-50', turn: turn('t9', 49), limit: 2000, pinned: [question, entry(message('b', 't9'), 51)] })
    expect(isEntryPage(page)).toBe(true)
    const state = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page })
    expect(state.mode).toBe('entries')
    expect(ids(state)).toEqual(['a', 'b'])
    expect(state.before).toBe('c-50')
    expect(state.turn?.entries_before).toBe(49)
    expect(state.limit).toBe(2000)
    // A pinned question among the items is not pinned too.
    expect(state.pinned.map(i => i.id)).toEqual(['question:p'])
  })

  it('a page by turns is one by turns, whatever it was asked as', () => {
    expect(isEntryPage(page([message('a', 't1')]))).toBe(false)
    expect(loaded([message('a', 't1')]).mode).toBe('turns')
  })

  it('prepends an older page by entries, moving the cursor and the turn up, skipping ids held', () => {
    let state = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: entryPage([at('c', 52), at('d', 53)], { older: true, before: 'c-52', turn: turn('t9', 51) }) })
    state = itemsReducer(state, { type: 'prepended', page: entryPage([at('a', 50), at('b', 51), at('c', 52)], { older: true, before: 'c-50', turn: turn('t9', 49) }) })
    expect(ids(state)).toEqual(['a', 'b', 'c', 'd'])
    expect(state.before).toBe('c-50')
    expect(state.turn?.entries_before).toBe(49)
    state = itemsReducer(state, { type: 'prepended', page: entryPage([entry(message('p', 't8', 1, '2026-10-02T09:59:00.000Z'), 49)], { older: false, turn: turn('t8', 0) }) })
    expect(ids(state)).toEqual(['p', 'a', 'b', 'c', 'd'])
    expect(state.older).toBe(false)
    expect(state.before).toBeUndefined()
    expect(state.revision).toBe(10)
  })

  it('an item of the first turn from behind the cut is kept aside for its page; a question of it is pinned too', () => {
    let state = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: entryPage([at('c', 52), at('d', 53)], { older: true, before: 'c-52', turn: turn('t9', 51) }) })
    // A tool call that started before the page's first entry, done now.
    state = itemsReducer(state, { type: 'upsert', item: message('old', 't9', 70, '2026-10-02T10:00:10.000Z', 10) })
    expect(ids(state)).toEqual(['c', 'd'])
    expect(state.aside.map(i => i.id)).toEqual(['old'])
    state = itemsReducer(state, { type: 'upsert', item: { ...message('question:q', 't9', 70, '2026-10-02T10:00:10.000Z', 11), kind: 'question', pending_id: 'q' } as Item })
    expect(ids(state)).toEqual(['c', 'd'])
    expect(state.pinned.map(i => i.id)).toEqual(['question:q'])
    expect(state.aside.map(i => i.id)).toEqual(['old', 'question:q'])
    // A new entry of the turn goes at its end.
    state = itemsReducer(state, { type: 'upsert', item: message('new', 't9', 80, '2026-10-02T10:01:00.000Z', 60) })
    expect(ids(state)).toEqual(['c', 'd', 'new'])
    // A turn loaded whole takes every item of it at its end, as before.
    let whole = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: entryPage([at('c', 52)], { older: true, before: 'c-52', turn: turn('t9', 0) }) })
    whole = itemsReducer(whole, { type: 'upsert', item: message('x', 't9', 70, '2026-10-02T09:00:10.000Z', 10) })
    expect(ids(whole)).toEqual(['c', 'x'])
  })

  it('a change from the stream, or a question’s record, keeps the entry held', () => {
    const question = { ...message('question:p', 't2', 3), kind: 'question', pending_id: 'p', entry: 7 } as Item
    let state = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: entryPage([at('c', 52), at('d', 53)], { older: true, before: 'c-52', turn: turn('t9', 51), pinned: [question] }) })
    state = itemsReducer(state, { type: 'upsert', item: { ...message('c', 't9', 60, '2026-10-02T10:00:52.000Z', 52), text: 'done' } as Item })
    expect(state.items[0]).toMatchObject({ version: 60, text: 'done', entry: 52 })
    state = itemsReducer(state, { type: 'pin', item: { ...question, entry: undefined, version: 9 } })
    expect(state.pinned[0]).toMatchObject({ version: 9, entry: 7 })
    state = itemsReducer(state, { type: 'upsert', item: { ...question, entry: undefined, version: 10 } })
    expect(state.pinned[0]).toMatchObject({ version: 10, entry: 7 })
  })

  it('a change that came between a page’s read and its arrival wins over the page', () => {
    let state = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: entryPage([at('c', 52), at('d', 53)], { older: true, before: 'c-52', turn: turn('t9', 51) }) })
    // The tool call completed (version 200) after its page was read (version 150).
    state = itemsReducer(state, { type: 'upsert', item: { ...message('old', 't9', 200, '2026-10-02T10:00:10.000Z', 10), text: 'done' } as Item })
    expect(ids(state)).toEqual(['c', 'd'])
    state = itemsReducer(state, { type: 'prepended', page: entryPage([entry(message('old', 't9', 150, '2026-10-02T10:00:10.000Z', 10), 51)], { older: true, before: 'c-51', turn: turn('t9', 50) }) })
    expect(ids(state)).toEqual(['old', 'c', 'd'])
    expect(state.items[0]).toMatchObject({ version: 200, text: 'done', entry: 51 })
    expect(state.aside).toEqual([])
    // A page read again (items aside let go meanwhile) updates what is held when newer.
    state = itemsReducer(state, { type: 'prepended', page: entryPage([entry({ ...message('old', 't9', 300, '2026-10-02T10:00:10.000Z', 10), text: 'later' } as Item, 51)], { older: true, before: 'c-51', turn: turn('t9', 50) }) })
    expect(ids(state)).toEqual(['old', 'c', 'd'])
    expect(state.items[0]).toMatchObject({ version: 300, text: 'later', entry: 51 })
  })

  it('switches a store read by turns to entries, keeping what the stream brought and the newer versions held', () => {
    let state = loaded([message('a', 't8'), message('b', 't9'), message('c', 't9')], true)
    // The stream: a newer version of `c`, and two new items after the page by entries was read.
    state = itemsReducer(state, { type: 'upsert', item: { ...message('c', 't9', 5), text: 'c-newer' } as Item })
    state = itemsReducer(state, { type: 'upsert', item: message('d', 't9', 6) })
    state = itemsReducer(state, { type: 'upsert', item: message('e', 't9', 7) })
    const question = { ...message('question:p', 't2'), kind: 'question', pending_id: 'p' } as Item
    const page = entryPage([at('b', 51), entry(message('c', 't9', 4), 52), at('d', 53)], { older: true, before: 'c-51', turn: turn('t9', 50), limit: 1000, pinned: [question], revision: 12 })
    const next = itemsReducer(state, { type: 'switched', page })
    expect(next.mode).toBe('entries')
    expect(ids(next)).toEqual(['b', 'c', 'd', 'e'])
    // The held version of `c` is newer: kept, with the page's entry.
    const c = next.items[1] as Item & { text: string }
    expect(c.version).toBe(5)
    expect(c.text).toBe('c-newer')
    expect(c.entry).toBe(52)
    expect(next.items[3].entry).toBeUndefined()
    expect(next.before).toBe('c-51')
    expect(next.turn?.entries_before).toBe(50)
    expect(next.limit).toBe(1000)
    expect(next.pinned.map(i => i.id)).toEqual(['question:p'])
    // The stream's anchor stays the first page's.
    expect(next.epoch).toBe('e1')
    expect(next.revision).toBe(12)
    // Switching twice, or a store by entries, changes nothing.
    expect(itemsReducer(next, { type: 'switched', page })).toBe(next)
  })

  it('never crashes on a malformed page by entries', () => {
    const state = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: entryPage([at('a', 1)]) })
    for (const bad of [{ ...entryPage([]), older: true, before: 7 }, { ...entryPage([]), generation: 'x' }, { ...entryPage([]), pinned: null }]) {
      expect(isEntryPage(bad)).toBe(false)
      expect(itemsReducer(state, { type: 'switched', page: bad as unknown as EntryPage })).toBe(state)
    }
    // A turn that is not one is no turn.
    const odd = itemsReducer(EMPTY_ITEMS, { type: 'loaded', page: { ...entryPage([at('a', 1)]), turn: { group_id: 7 } as unknown as PageTurn } })
    expect(odd.turn).toBeUndefined()
    expect(odd.mode).toBe('entries')
  })
})

