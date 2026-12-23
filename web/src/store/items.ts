// One session's items, as a pure reducer (plan 4c decision 4): a first page,
// older pages prepended, and the item stream's upserts and removals.
//
// Two kinds of page feed it (redesign 2026-12 §5.1). A page by entries
// (`EntryPage`, the newest `ENTRY_PAGE` entries, older ones by cursor) is
// the usual one: `mode` is `entries`, its items carry their `entry`, and
// `turn` tells the turn its first item is in. A page by turns (`ItemPage`,
// whole groups) is the way to a session whose index is not ready: `mode`
// is `turns`, and `switched` moves the store to entries once it is,
// keeping every item held and its order.
//
// - An item is replaced in place by id, only by a version at least the
//   one held; a question's verdict `delivered: true` sticks (ACP core §4.6).
// - Order is by `first_event_id`, the event that made the item (the same
//   on a page, in the stream and in a question's record), never by time:
//   two events may share one. A new id joins its group (`turn_id`, or
//   `start` before the first turn) at the group's end when that group is
//   loaded and the item is not from above the cut; it starts a new group
//   at the end when it is newer than every loaded item (no older groups
//   left, or its first event is at least the first held item's);
//   otherwise it is from above the loaded range: kept aside by id, the
//   newest version, until its page comes (`prepended`), where the higher
//   version wins, so a change that came between the page's read and its
//   arrival is not lost. A question of it is pinned as well. The items
//   aside are at most `ASIDE_MAX`: past it the oldest goes, and
//   `asideDropped` counts it, so a page read meanwhile is read again.
// - `turn_id` is an opaque key: never parsed.
// - Anything that is not an item is ignored: the reducer never throws.
import type { EntryPage, Item, ItemPage, PageTurn } from '../generated/view'
import { foldVerdict } from '../lib/delivery'

/** How many items from above the loaded range are kept aside. */
export const ASIDE_MAX = 256

export type Page = ItemPage | EntryPage

export interface ItemsState {
  /** How the pages are read: by whole turns, or by entries (the cursor
   *  `before`). */
  mode: 'turns' | 'entries'
  before_turn?: string
  /** The cursor of the entries before the first held (`mode: 'entries'`). */
  before?: string
  /** The turn the first held item is in, with how many of its entries
   *  come before it (`mode: 'entries'`). */
  turn?: PageTurn
  /** The hat's limit of entries loaded by themselves per turn, when set. */
  limit?: number
  items: Item[]
  /** Bounded question reads whose groups have not been paged in. */
  pinned: Item[]
  /** Items the stream brought from above the loaded range, by id, each
   *  the newest version, oldest arrival first: their pages take them. */
  aside: Item[]
  /** How many items aside were let go for `ASIDE_MAX`, ever. */
  asideDropped: number
  /** Groups exist before the first loaded one. */
  older: boolean
  /** The first page's anchor: where the item stream resumes. */
  epoch: string
  revision: number
}

export type ItemsAction =
  /** The first page, or a resync's: replaces everything. */
  | { type: 'loaded'; page: Page }
  /** An older page: its items go first, skipping ids already held. */
  | { type: 'prepended'; page: Page }
  /** The session's index is ready: the newest page by entries joins a
   *  store read by turns, which goes on by entries. */
  | { type: 'switched'; page: EntryPage }
  | { type: 'upsert'; item: Item }
  | { type: 'pin'; item: Item }
  | { type: 'removed'; id: string }

export const EMPTY_ITEMS: ItemsState = { mode: 'turns', items: [], pinned: [], aside: [], asideDropped: 0, older: false, epoch: '', revision: 0 }

/** Whether `value` has what the store reads of an item. */
export function isItem(value: unknown): value is Item {
  if (!value || typeof value !== 'object') return false
  const v = value as Record<string, unknown>
  return (
    typeof v.id === 'string' &&
    typeof v.version === 'number' &&
    Number.isFinite(v.version) &&
    typeof v.ts === 'string' &&
    typeof v.kind === 'string' &&
    (v.turn_id === undefined || typeof v.turn_id === 'string')
  )
}

/** Whether `value` is a page the store can take. */
export function isItemPage(value: unknown): value is Page {
  if (!value || typeof value !== 'object') return false
  const v = value as Record<string, unknown>
  return (
    Array.isArray(v.items) &&
    typeof v.older === 'boolean' &&
    typeof v.epoch === 'string' &&
    typeof v.revision === 'number'
  )
}

/** Whether `value` is a page by entries: it says its `generation`, and
 *  `before` is a cursor when `older`. */
export function isEntryPage(value: unknown): value is EntryPage {
  if (!isItemPage(value)) return false
  const v = value as unknown as Record<string, unknown>
  return typeof v.generation === 'number' && typeof v.entries === 'number' && Array.isArray(v.pinned) && (v.before === undefined || typeof v.before === 'string') && (!v.older || typeof v.before === 'string')
}

/** The page's turn, when it is one by entries and tells it. */
function turnOf(page: Page): PageTurn | undefined {
  if (!isEntryPage(page) || !page.turn || typeof page.turn !== 'object') return undefined
  const t = page.turn as Record<string, unknown>
  return typeof t.group_id === 'string' && typeof t.text === 'string' && typeof t.started_at === 'string' && typeof t.entries_before === 'number' && typeof t.entries === 'number' ? page.turn : undefined
}

/** The hat's limit the page tells, a whole positive number, or none. */
function limitOf(page: Page): number | undefined {
  if (!isEntryPage(page)) return undefined
  return typeof page.limit === 'number' && Number.isInteger(page.limit) && page.limit > 0 ? page.limit : undefined
}

const groupOf = (item: Item): string => item.turn_id ?? 'start'

/** `next` with the entry `held` has when `next` names none: the stream
 *  does not number items, a question's record may not either. */
const keepEntry = (next: Item, held: Item): Item => next.entry === undefined && held.entry !== undefined ? { ...next, entry: held.entry } : next

/** The item's place in the session's order: the event that made it. A
 *  server from before it is told of lacks it: its last event, then. */
export function orderOf(item: Item): number {
  return typeof item.first_event_id === 'number' ? item.first_event_id : item.version
}

/** The newer of a page's item and one held elsewhere (a pin, an item kept
 *  aside): the page's entry kept, a question's verdict sticking either
 *  way; the page's own when nothing else is held. */
function newer(page: Item, other: Item | undefined): Item {
  if (!other) return page
  const merged = other.version > page.version ? foldVerdict(page, other) : foldVerdict(other, page)
  return page.entry === undefined ? merged : { ...merged, entry: page.entry }
}

/** `item` kept aside, in place of an older version of it; past
 *  `ASIDE_MAX` the oldest goes, counted. */
function putAside(state: ItemsState, item: Item): ItemsState {
  const at = state.aside.findIndex(held => held.id === item.id)
  if (at >= 0) {
    if (item.version < state.aside[at].version) return state
    const aside = state.aside.slice()
    aside[at] = foldVerdict(aside[at], item)
    return { ...state, aside }
  }
  const aside = [...state.aside, item]
  const dropped = Math.max(0, aside.length - ASIDE_MAX)
  return { ...state, aside: aside.slice(dropped), asideDropped: state.asideDropped + dropped }
}

/** The items of `list` that are items, each id once (the first kept). */
function distinct(list: readonly unknown[], held: ReadonlySet<string> = new Set()): Item[] {
  const seen = new Set(held)
  const positions = new Map<string, number>()
  const out: Item[] = []
  for (const value of list) {
    if (isItem(value) && !seen.has(value.id)) {
      seen.add(value.id)
      positions.set(value.id, out.length)
      out.push(value)
    } else if (isItem(value) && !held.has(value.id)) {
      const at = positions.get(value.id)
      if (at !== undefined && value.version >= out[at].version) out[at] = foldVerdict(out[at], value)
    }
  }
  return out
}

/** `before_turn` for the next older page: the first loaded item's turn.
 *  Absent when nothing is older, or the first group is the session's start. */
export function beforeTurnOf(state: ItemsState): string | undefined {
  if (!state.older) return undefined
  return state.before_turn ?? state.items[0]?.turn_id
}

/** The key of the group `item` is in. */
export const groupKeyOf = groupOf

/** The items the page's pinned questions join (`switched`, `loaded`):
 *  the page's, each not among `items`, then those held that are not
 *  among the page's either. */
function pinnedOf(page: Page, items: Item[], held: Item[] = []): Item[] {
  const shown = new Set(items.map(item => item.id))
  const pins = isEntryPage(page) ? page.pinned.filter(item => isItem(item) && !shown.has(item.id)) : []
  const have = new Set(pins.map(item => item.id))
  return [...pins, ...held.filter(item => !shown.has(item.id) && !have.has(item.id))].slice(-256)
}

/** The page's items with the versions held folded in: a held item at
 *  least as new as the page's stays, with the page's `entry` (the stream
 *  does not number items); a question's verdict sticks either way. */
function fold(page: readonly Item[], held: ReadonlyMap<string, Item>): Item[] {
  return page.map(item => {
    const have = held.get(item.id)
    if (!have || have.version < item.version) return item
    const folded = foldVerdict(item, have)
    return item.entry === undefined ? folded : { ...folded, entry: item.entry }
  })
}

/** Whether a new item of a group not loaded comes after every held one. */
function isNewer(state: ItemsState, item: Item): boolean {
  if (!state.older || state.items.length === 0) return true
  return orderOf(item) >= orderOf(state.items[0])
}

/** An item from above the loaded range: aside, and pinned when it is a
 *  question (shown till its page comes). */
function above(state: ItemsState, item: Item): ItemsState {
  const next = putAside(state, item)
  return item.kind === 'question' ? { ...next, pinned: [...next.pinned, item].slice(-256) } : next
}

export function itemsReducer(state: ItemsState, action: ItemsAction): ItemsState {
  switch (action.type) {
    case 'loaded': {
      if (!isItemPage(action.page)) return state
      const { page } = action
      const items = distinct(page.items)
      if (isEntryPage(page)) {
        return { mode: 'entries', items, pinned: pinnedOf(page, items), aside: [], asideDropped: 0, older: page.older, before: page.older ? page.before : undefined, turn: turnOf(page), limit: limitOf(page), epoch: page.epoch, revision: page.revision }
      }
      return { mode: 'turns', items, pinned: [], aside: [], asideDropped: 0, older: page.older, epoch: page.epoch, revision: page.revision, before_turn: page.before_turn }
    }
    case 'prepended': {
      if (!isItemPage(action.page)) return state
      const { page } = action
      const held = new Map(state.items.map((item) => [item.id, item]))
      // The page's items: those held already update what is held when
      // the page's version is higher (the page read again after items
      // aside were let go); the rest go first, the newer of each and
      // what was pinned or kept aside for it.
      const updated = new Map<string, Item>()
      const before: Item[] = []
      for (const item of distinct(page.items)) {
        const have = held.get(item.id)
        if (have) {
          if (item.version > have.version) updated.set(item.id, newer(item, have))
          continue
        }
        before.push(newer(newer(item, state.pinned.find(p => p.id === item.id)), state.aside.find(a => a.id === item.id)))
      }
      const joined = new Set(before.map(i => i.id))
      const items = [...before, ...state.items.map(item => updated.get(item.id) ?? item)]
      const pinned = state.pinned.filter(i => !joined.has(i.id))
      const aside = state.aside.filter(i => !joined.has(i.id) && !updated.has(i.id))
      if (state.mode === 'entries') {
        if (!isEntryPage(page)) return state
        return { ...state, items, pinned, aside, older: page.older, before: page.older ? page.before : undefined, turn: turnOf(page) ?? (before.length ? undefined : state.turn), limit: limitOf(page) ?? state.limit }
      }
      return { ...state, items, pinned, aside, older: page.older, before_turn: 'before_turn' in page ? page.before_turn : undefined }
    }
    case 'switched': {
      const { page } = action
      if (!isEntryPage(page) || state.mode !== 'turns') return state
      const held = new Map([...state.aside, ...state.items].map(item => [item.id, item]))
      const base = fold(distinct(page.items), held)
      const ids = new Set(base.map(item => item.id))
      // What the stream brought after the page was read: the items held
      // after the page's last that the page does not hold. A store that
      // shares nothing with the page (everything changed) is replaced.
      let last = -1
      state.items.forEach((item, at) => { if (ids.has(item.id)) last = at })
      const tail = state.items.slice(last + 1).filter(item => !ids.has(item.id))
      const items = [...base, ...tail]
      return { mode: 'entries', items, pinned: pinnedOf(page, items, state.pinned), aside: state.aside.filter(item => !ids.has(item.id)), asideDropped: state.asideDropped, older: page.older, before: page.older ? page.before : undefined, turn: turnOf(page), limit: limitOf(page), epoch: state.epoch, revision: Math.max(state.revision, page.revision) }
    }
    case 'pin':
    case 'upsert': {
      const { item } = action
      if (!isItem(item)) return state
      const at = state.items.findIndex((held) => held.id === item.id)
      if (at >= 0) {
        if (item.version < state.items[at].version) return state
        const items = state.items.slice()
        items[at] = keepEntry(foldVerdict(state.items[at], item), state.items[at])
        return { ...state, items }
      }
      const pinned = state.pinned.findIndex(p => p.id === item.id)
      if (pinned >= 0) {
        if (item.version < state.pinned[pinned].version) return state
        const pins = state.pinned.slice()
        pins[pinned] = keepEntry(foldVerdict(pins[pinned], item), pins[pinned])
        return { ...state, pinned: pins }
      }
      const group = groupOf(item)
      let last = -1
      for (let i = 0; i < state.items.length; i++) if (groupOf(state.items[i]) === group) last = i
      if (last >= 0) {
        // A page by entries cuts its first turn: an item of that turn from
        // before the cut (a tool call that started before the page's first
        // entry, done now) belongs above, where its page brings it: kept
        // aside till then. The stream does not number items, so the event
        // that made each tells.
        if (state.mode === 'entries' && group === groupOf(state.items[0]) && (state.turn?.entries_before ?? 0) > 0 && orderOf(item) < orderOf(state.items[0])) {
          return above(state, item)
        }
        const items = state.items.slice()
        items.splice(last + 1, 0, item)
        return { ...state, items }
      }
      if (isNewer(state, item)) return { ...state, items: [...state.items, item] }
      // A turn not loaded (4a-i O-6): its page brings it.
      return above(state, item)
    }
    case 'removed': {
      if (typeof action.id !== 'string') return state
      const items = state.items.filter((item) => item.id !== action.id)
      const pinned = state.pinned.filter(item => item.id !== action.id)
      const aside = state.aside.filter(item => item.id !== action.id)
      return items.length === state.items.length && pinned.length === state.pinned.length && aside.length === state.aside.length ? state : { ...state, items, pinned, aside }
    }
    default:
      return state
  }
}
