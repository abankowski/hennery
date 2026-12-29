import Markdown from '../Markdown'
import { CutNote } from './parts'
import type { ItemEnv, ItemOf } from './types'

const labels = {
  in_progress: 'Compacting conversation…',
  completed: 'Conversation compacted',
  failed: 'Conversation compaction failed',
  cancelled: 'Conversation compaction cancelled',
}

export default function Compaction({ item, env }: { item: ItemOf<'compaction'>; env: ItemEnv }) {
  const label = labels[item.status]
  if (!item.summary && !item.error && !item.truncated) {
    return <p className="unrec fade-in">{label}</p>
  }
  return (
    <details className="unrec fade-in">
      <summary>{label}</summary>
      {item.summary && <Markdown>{item.summary}</Markdown>}
      {item.error && <p>{item.error}</p>}
      {item.truncated && <CutNote sessionId={env.sessionId}>The compaction summary was cut.</CutNote>}
    </details>
  )
}
