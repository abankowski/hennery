import type { ToolContent } from '../../generated/view'
import Markdown from '../Markdown'
import { CutNote } from './parts'
import { inputText, ToolContentBlock } from './ToolCall'
import type { ItemEnv, ItemOf } from './types'

function NativeId({ label, value }: { label: string; value: unknown }) {
  return typeof value === 'string' ? <div><dt>{label}</dt><dd><bdi>{value}</bdi></dd></div> : null
}

/** Native provider sessions are evidence, not navigable Hennery session IDs. */
export function Subagent({ item, env }: { item: ItemOf<'subagent'>; env: ItemEnv }) {
  const state = typeof item.state?.state === 'string' ? item.state.state : undefined
  const background = item.state?.background_active
  const hasBackground = typeof background === 'number' && Number.isFinite(background) && background > 0
  const status = state === 'requires_action' ? 'Waiting on input' : state === 'idle' ? hasBackground ? 'Background' : 'Idle' : state === 'running' ? 'Running' : state || 'State unreported'
  const colour = state === 'requires_action' ? 'var(--st-wait)' : state === 'idle' && hasBackground ? 'var(--st-background-fg)' : state === 'running' ? 'var(--st-run)' : 'var(--fg-quiet)'
  return (
    <details className="native-event fade-in">
      <summary>
        <span className="native-event-kind">Subagent</span>
        <span className="native-event-title">{typeof item.title === 'string' && item.title ? item.title : 'Untitled subagent'}</span>
        <span className="native-event-status" style={{ color: colour }}>{status}</span>
      </summary>
      <div className="native-event-body">
        {typeof item.description === 'string' && <div className="think-body"><Markdown>{item.description}</Markdown></div>}
        {typeof item.state?.stop_reason === 'string' && <p className="item-note">Stop reason: <bdi>{item.state.stop_reason}</bdi></p>}
        {typeof background === 'number' && Number.isFinite(background) && background >= 0 && <p className="item-note">{background} background task{background === 1 ? '' : 's'}</p>}
        <dl className="native-event-ids"><NativeId label="Native session" value={item.session_id} /></dl>
        {item.truncated && <CutNote sessionId={env.sessionId}>Part of this subagent update was cut.</CutNote>}
      </div>
    </details>
  )
}

// Preserve malformed/newer evidence as text instead of passing object values
// to React. Valid blocks use the same renderer as tool output.
function messageBlock(block: ToolContent): ToolContent {
  const value = block as unknown
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    const b = value as Record<string, unknown>
    const optionalText = (key: string) => b[key] === undefined || typeof b[key] === 'string'
    switch (b.type) {
      case 'text': if (typeof b.text === 'string') return block; break
      case 'diff': if (typeof b.path === 'string' && typeof b.new_text === 'string' && optionalText('old_text')) return block; break
      case 'image': if (typeof b.mime_type === 'string' && optionalText('data')) return block; break
      case 'terminal': if (typeof b.terminal_id === 'string') return block; break
      case 'other': if (typeof b.raw === 'string') return block; break
      default: return { type: 'other', raw: inputText(value) }
    }
  }
  return { type: 'other', raw: inputText(value) }
}

/** This content is a message between provider sessions, never a root reply. */
export function SessionMessage({ item, env }: { item: ItemOf<'session_message'>; env: ItemEnv }) {
  const content = Array.isArray(item.content) ? item.content : undefined
  return (
    <details className="native-event native-session-message fade-in">
      <summary><span className="native-event-title">Message between sessions</span><span className="native-event-kind">{content === undefined ? 'Content unreported' : content.length === 0 ? 'No content' : `${content.length} content block${content.length === 1 ? '' : 's'}`}</span></summary>
      <div className="native-event-body">
        {content?.map((block, index) => <ToolContentBlock key={index} block={messageBlock(block)} />)}
        <dl className="native-event-ids">
          <NativeId label="Native message" value={item.message_id} />
          <NativeId label="From session" value={item.sender_session_id} />
          <NativeId label="To session" value={item.recipient_session_id} />
          <NativeId label="Sender message" value={item.sender_message_id} />
          <NativeId label="Recipient message" value={item.recipient_message_id} />
        </dl>
        {item.truncated && <CutNote sessionId={env.sessionId}>Part of this session message was cut.</CutNote>}
      </div>
    </details>
  )
}
