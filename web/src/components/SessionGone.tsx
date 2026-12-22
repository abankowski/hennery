// A session that is gone (redesign 2026-12 §5, boards `GoneLeft`, `GoneLink`,
// `GonePhone`): what a delete left behind, or an address no session has.
//
// - `GoneLeft`: "<title> was deleted" with a "What is left" list: the
//   agent's own transcript still on its host, the kept branch of a managed
//   worktree, and an unsent draft, which keeps its text and offers Copy.
// - `GoneLink`: "No session at this address" for an id that never was a
//   session here (a 404), or a link cut short.
import { useState, type ReactNode } from 'react'
import type { DeleteResult, HostRemovalItem, SessionLeftovers, WorkspaceLeftover } from '../generated/protocol'
import { agentLabel } from '../lib/agent'
import { PATH } from '../lib/views'
import { Link } from '../router'
import { deleteNotes } from './sessionWords'
import { Icon } from './ui'

export interface Leftover {
  key: string
  icon: 'document-text' | 'code-bracket' | 'chat-bubble-left'
  title: ReactNode
  detail: ReactNode
  /** The draft's text, for Copy. */
  copy?: string
}

interface Sources {
  /** The session's agent, as the API names it. */
  agent?: string
  /** The session's host, for a delete made here (its result names none). */
  hostId?: string
  hostName: (id: string | undefined) => string
  /** Whether the host is connected now; undefined while unknown. */
  hostConnected: (id: string | undefined) => boolean | undefined
  /** A delete made here: its answer. */
  result?: DeleteResult
  /** A session found gone: what the server still knows of it. */
  leftovers?: SessionLeftovers
  /** The unsent draft, kept. */
  draft?: string
}

/** The "What is left" list, in the order the board shows it: transcript,
 *  branch, draft. Empty when the delete left nothing. */
export function leftoversOf(s: Sources): Leftover[] {
  const agent = agentLabel(s.agent ?? '') || 'The agent'
  const out: Leftover[] = []
  const transcript = (hostId: string | undefined, state: 'pending' | 'partial' | 'noted', notes: string[]) => {
    const host = s.hostName(hostId)
    const offline = s.hostConnected(hostId) === false
    const said = notes.length > 0 && <> <bdi>{notes.join(' ')}</bdi></>
    out.push({
      key: `transcript-${hostId ?? ''}`,
      icon: 'document-text',
      title: state === 'pending'
        ? <>{agent}’s own transcript is still on <bdi>{host}</bdi></>
        : state === 'partial'
          ? <>{agent}’s own transcript was removed only in part on <bdi>{host}</bdi></>
          : <>{agent}’s own transcript was removed on <bdi>{host}</bdi>, with a note</>,
      detail: state === 'pending'
        ? <>{offline ? <><bdi>{host}</bdi> is offline. </> : ''}Hennery deletes it when the host connects.{said}</>
        : state === 'partial'
          ? <>Some of it stays there.{said}</>
          : <bdi>{notes.join(' ')}</bdi>,
    })
  }
  if (s.result) {
    const t = s.result.host_transcript
    const notes = [...deleteNotes(s.result), ...(t?.notes ?? []).map(String)]
    if (t?.state === 'pending') transcript(s.hostId, 'pending', notes)
    else if (t?.state === 'partial') transcript(s.hostId, 'partial', notes)
    else if (notes.length > 0) transcript(s.hostId, 'noted', notes)
  } else if (s.leftovers) {
    for (const record of s.leftovers.host_transcript) {
      const notes = (record.last_result?.notes ?? []).map(String)
      if (record.state === 'pending') transcript(record.host_id, 'pending', notes)
      else if ((record.last_result?.remaining?.length ?? 0) > 0) transcript(record.host_id, 'partial', notes)
    }
  }
  const workspace: WorkspaceLeftover | undefined = s.result?.workspace ?? s.leftovers?.workspace
  if (workspace) {
    out.push({
      key: 'workspace',
      icon: 'code-bracket',
      title: <>The branch <code><bdi>{workspace.branch}</bdi></code> is kept</>,
      detail: <>Its worktree is removed when nobody uses it. <Link to={PATH.worktrees}>See worktrees</Link></>,
    })
  }
  if (s.draft && s.draft.trim() !== '') {
    out.push({
      key: 'draft',
      icon: 'chat-bubble-left',
      title: 'You had not sent a message',
      // Whole, and selectable: when the clipboard is out of reach it is
      // what the draft can be taken from.
      detail: <span className="gone-draft" tabIndex={0}><bdi>{s.draft}</bdi></span>,
      copy: s.draft,
    })
  }
  return out
}

/** Whether a transcript record still counts as something left. */
export function transcriptLeft(records: readonly HostRemovalItem[]): boolean {
  return records.some(record => record.state === 'pending' || (record.last_result?.remaining?.length ?? 0) > 0)
}

function CopyButton({ text }: { text: string }) {
  const [status, setStatus] = useState('')
  const copy = async () => {
    try {
      if (!navigator.clipboard?.writeText) throw new Error('clipboard unavailable')
      await navigator.clipboard.writeText(text)
      setStatus('Copied')
    } catch {
      setStatus('Copy unavailable. Select the text to copy it.')
    }
  }
  return <>
    <button type="button" className="btn btn-secondary btn-sm" onClick={() => void copy()}>{status === 'Copied' ? 'Copied' : 'Copy'}</button>
    {status && <span role="status" className={status === 'Copied' ? 'sr-only' : 'item-note'}>{status}</span>}
  </>
}

export function GoneLeft({ title, left, newHref, focusRef }: { title: string; left: Leftover[]; newHref?: string; focusRef?: React.Ref<HTMLAnchorElement> }) {
  return <div className="gone" role="status">
    <span className="gone-i" aria-hidden="true"><Icon name="trash" size={22} /></span>
    <h1 className="t-title"><bdi>{title}</bdi> was deleted</h1>
    <p>Its conversation, questions and images are gone from Hennery for good.</p>
    {left.length > 0 && <>
      <h2 className="gone-h">What is left</h2>
      <ul className="left">
        {left.map(item => <li key={item.key}>
          <Icon name={item.icon} size={18} />
          <div><strong>{item.title}</strong><span>{item.detail}</span></div>
          {item.copy !== undefined && <CopyButton text={item.copy} />}
        </li>)}
      </ul>
    </>}
    <div className="gone-a">
      <Link to="/sessions" className="btn btn-primary" ref={focusRef}>All sessions</Link>
      <Link to={newHref ?? '/new'} className="btn btn-secondary"><Icon name="plus" size={16} />New session</Link>
    </div>
  </div>
}

export function GoneLink({ id, focusRef }: { id: string; focusRef?: React.Ref<HTMLAnchorElement> }) {
  return <div className="gone" role="status">
    <span className="gone-i" aria-hidden="true"><Icon name="question-mark-circle" size={22} /></span>
    <h1 className="t-title">No session at this address</h1>
    <p>It was deleted, or the link is not complete.</p>
    <p className="t-mono gone-id"><bdi>{id}</bdi></p>
    <div className="gone-a">
      <Link to="/sessions" className="btn btn-primary" ref={focusRef}>All sessions</Link>
      <Link to="/sessions?search=1" className="btn btn-secondary"><Icon name="magnifying-glass" size={16} />Find a session</Link>
    </div>
  </div>
}
