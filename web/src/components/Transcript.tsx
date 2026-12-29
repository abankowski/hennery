// A session's items, in the order the store holds them (the collector folds
// the events, D1): one renderer per kind, each in its own error boundary
// keyed by the item's id.
//
// A row renders again only when its item (a new object for each version the
// store takes) or the session's environment changes: an upsert at the tail
// does not parse every message's Markdown again.
//
// Each row (an item, or a run of tool calls) is wrapped in `.entry` with
// `data-item-id` (its first item's) and `data-items` (every id of a run),
// so the view can find the row of an item: to keep the reader's place when
// rows above change, to tell which turn is at the top of the view, and to
// scroll to an item after a jump (redesign 2026-12 §5.1).
import { Fragment, memo } from 'react'
import { useToolDisclosure } from '../lib/toolDisplay'
import { clockTime } from '../lib/time'
import type { Item, ReviewResult } from '../generated/view'
import ResultReadObserver from './ResultReadObserver'
import ResultReview from './ResultReview'
import ItemBoundary from './ItemBoundary'
import AgentMessage from './items/AgentMessage'
import Compaction from './items/Compaction'
import Marker from './items/Marker'
import PlanItem from './items/PlanItem'
import PluginContext from './items/PluginContext'
import QuestionCard from './items/QuestionCard'
import Thinking from './items/Thinking'
import ToolCall from './items/ToolCall'
import { Subagent, SessionMessage } from './items/NativeEvents'
import Terminal from './items/Terminal'
import Unrecognised from './items/Unrecognised'
import UserTurn from './items/UserTurn'
import { ArtifactCard } from './SessionFiles'
import { Icon } from '../lib/ui'
import type { ItemEnv, ItemOf } from './items/types'

export function ItemView({ item, env }: { item: Item; env: ItemEnv }) {
  switch (item.kind) {
    case 'artifact': return <ArtifactCard artifact={item.artifact} />
    case 'plugin_context':
      return <PluginContext item={item} />
    case 'user_turn':
      return <UserTurn item={item} env={env} />
    case 'message':
      return <AgentMessage item={item} env={env} />
    case 'thinking':
      return <Thinking item={item} env={env} />
    case 'terminal':
      return <Terminal item={item} />
    case 'subagent':
      return <Subagent item={item} env={env} />
    case 'session_message':
      return <SessionMessage item={item} env={env} />
    case 'tool_call':
      return <ToolCall item={item} env={env} />
    case 'plan':
      return <PlanItem item={item} env={env} />
    case 'compaction':
      return <Compaction item={item} env={env} />
    case 'question':
      return <QuestionCard item={item} env={env} />
    case 'marker':
      return <Marker item={item} env={env} />
    case 'unrecognised':
      return <Unrecognised item={item} env={env} />
    default: {
      // A kind from a newer server: named, never dropped.
      const kind = String((item as { kind?: unknown }).kind)
      return (
        <details className="unrec fade-in">
          <summary>
            Unsupported item (<bdi>{kind}</bdi>)
          </summary>
        </details>
      )
    }
  }
}

/** A tool call's `fabricated` as text, read outside its renderer so the
 *  boundary can show it whatever the renderer does. */
export function fabricatedOf(item: Item): string | undefined {
  if (item.kind !== 'tool_call') return undefined
  const fabricated = (item as { fabricated?: unknown }).fabricated
  if (fabricated === undefined) return undefined
  return typeof fabricated === 'string' ? fabricated : ''
}

const Row = memo(function Row({ item, env }: { item: Item; env: ItemEnv }) {
  return (
    <ItemBoundary version={item.version} fabricated={fabricatedOf(item)}>
      <ItemView item={item} env={env} />
    </ItemBoundary>
  )
})

/** Runs of adjacent tool calls and terminal evidence from the same turn
 *  and the same speaker (the root's, or one subagent's); everything else
 *  stays its own group of one. A turn-less item (no `turn_id`) never joins
 *  a run — there is nothing to confirm it belongs. */
export function groupToolCallRuns(items: Item[]): Item[][] {
  const groups: Item[][] = []
  for (const item of items) {
    const head = groups[groups.length - 1]?.[0]
    if ((item.kind === 'tool_call' || item.kind === 'terminal') && (head?.kind === 'tool_call' || head?.kind === 'terminal') && item.turn_id !== undefined && item.turn_id === head.turn_id && item.subagent === head.subagent) {
      groups[groups.length - 1].push(item)
    } else {
      groups.push([item])
    }
  }
  return groups
}

/** Tools and terminal evidence, collapsed behind one line by default; expanding
 *  shows every call exactly as it renders on its own. */
function ToolCallGroup({ items, env }: { items: Array<ItemOf<'tool_call'> | ItemOf<'terminal'>>; env: ItemEnv }) {
  const [open, setOpen] = useToolDisclosure()
  const tools = items.filter(item => item.kind === 'tool_call').length
  const terminals = items.length - tools
  const summary = [tools ? `${tools} tool call${tools === 1 ? '' : 's'}` : '', terminals ? `${terminals} terminal${terminals === 1 ? '' : 's'}` : ''].filter(Boolean).join(' · ')
  return (
    <div className="tool-group fade-in">
      <button type="button" className="tool-line" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon.Wrench size={16} />
        <span className="tool-name">{open ? terminals ? 'Hide tools and terminals' : 'Hide tool calls' : summary}</span>
      </button>
      {open && items.map((item) => <Row key={item.id} item={item} env={env} />)}
    </div>
  )
}

/** What a subagent's entries are labelled: the title of its `subagent`
 *  item among the loaded items, else "Subagent"; two subagents with one
 *  title are numbered in the order they first appeared ("Scout 1",
 *  "Scout 2"), so that several at once can be told apart. Keyed by the
 *  child's native session id. */
/** Each subagent's title from its entry, by the child's session id. */
export function subagentTitles(items: Item[]): Map<string, string> {
  const titles = new Map<string, string>()
  for (const item of items) {
    if (item.kind === 'subagent' && typeof item.session_id === 'string' && !titles.has(item.session_id)) {
      titles.set(item.session_id, typeof item.title === 'string' && item.title.trim() ? item.title.trim() : 'Subagent')
    }
  }
  return titles
}

export function subagentLabels(items: Item[]): Map<string, string> {
  const titles = subagentTitles(items)
  const ids: string[] = []
  for (const item of items) {
    if (typeof item.subagent === 'string' && !ids.includes(item.subagent)) ids.push(item.subagent)
    if (item.kind === 'subagent' && typeof item.session_id === 'string' && !ids.includes(item.session_id)) ids.push(item.session_id)
  }
  const count = new Map<string, number>()
  for (const id of ids) {
    const title = titles.get(id) ?? 'Subagent'
    count.set(title, (count.get(title) ?? 0) + 1)
  }
  // A title two children share is numbered in the order they first
  // appeared; a number another child's title already reads as is skipped,
  // so no two labels are ever the same.
  const taken = new Set<string>()
  for (const id of ids) {
    const title = titles.get(id) ?? 'Subagent'
    if ((count.get(title) ?? 0) === 1) taken.add(title)
  }
  const seen = new Map<string, number>()
  const labels = new Map<string, string>()
  for (const id of ids) {
    const title = titles.get(id) ?? 'Subagent'
    if ((count.get(title) ?? 0) > 1) {
      let n = seen.get(title) ?? 0
      do n += 1
      while (taken.has(`${title} ${n}`))
      seen.set(title, n)
      taken.add(`${title} ${n}`)
      labels.set(id, `${title} ${n}`)
    } else {
      labels.set(id, title)
    }
  }
  return labels
}

/** A label's title and its number apart: the number keeps its place when
 *  the title is cut short. */
export function splitLabel(label: string, title: string): { title: string; n?: string } {
  const m = /^(.*) (\d+)$/.exec(label)
  if (m && m[1] === title) return { title: m[1], n: m[2] }
  return { title: label }
}

function SubagentTag({ label, title }: { label: string; title: string }) {
  const parts = splitLabel(label, title)
  return <div className="subagent-tag"><Icon.Branch size={12} /><span className="subagent-tag-title">{parts.title}</span>{parts.n && <span className="subagent-tag-n">{parts.n}</span>}</div>
}

export default function Transcript({ items, env, turnEnds, waiting = false, review }: { items: Item[]; env: ItemEnv; turnEnds?: ReadonlyMap<string, string>; waiting?: boolean; review?: ReviewResult }) {
  if (items.length === 0) return <p className="transcript-empty">Nothing in this session yet.</p>
  const groups = groupToolCallRuns(items)
  const labels = subagentLabels(items)
  const titles = subagentTitles(items)
  return (
    <>
      {groups.map((group, index) => {
        const first = group[0]
        const last = group[group.length - 1]
        const next = groups[index + 1]?.[0]
        const end = last.turn_id && last.turn_id !== next?.turn_id ? turnEnds?.get(last.turn_id) : undefined
        const reviewEnd = review && last.turn_id === review.turn_id && last.turn_id !== next?.turn_id
        const subagent = typeof first.subagent === 'string' ? first.subagent : undefined
        return <Fragment key={first.id}>
          {!(first.kind === 'plan' && Array.isArray(first.entries) && first.entries.length === 0) && <div className={subagent ? 'entry entry-subagent' : 'entry'} data-item-id={first.id} data-items={group.length > 1 ? group.map(item => item.id).join(' ') : undefined} data-subagent={subagent}>
            {subagent && <SubagentTag label={labels.get(subagent) ?? 'Subagent'} title={titles.get(subagent) ?? 'Subagent'} />}
            {group.length > 1 ? <ToolCallGroup items={group as Array<ItemOf<'tool_call'> | ItemOf<'terminal'>>} env={env} /> : <Row item={first} env={env} />}
          </div>}
          {end && <div className="divider turn-complete"><span>Turn complete{waiting && index === groups.length - 1 ? ' — waiting for input' : ''} · <time dateTime={end}>{clockTime(end)}</time></span></div>}
          {reviewEnd && <div className="result-review-footer">
            <ResultReview key={review.event_id} id={env.sessionId} review={review} />
            <ResultReadObserver key={review.event_id} id={env.sessionId} review={review} lastItem={last} />
          </div>}
        </Fragment>
      })}
    </>
  )
}
