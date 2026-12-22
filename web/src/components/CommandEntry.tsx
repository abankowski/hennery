import { useActionSnapshot } from '../app-actions'
import { modLabel } from '../lib/commands'
import { Icon } from './ui'
/** The rail's search field (redesign 2026-12 §1): "Jump to… ⌘K" opens the
 *  command palette. Collapsed, it is the search icon alone. */
export default function CommandEntry({ compact = false }: { compact?: boolean }) {
  const actions = useActionSnapshot()
  const enabled = actions?.get('open-commands')?.enabled
  return <button type="button" className="rail-find command-entry" aria-label="Jump to" disabled={!enabled} onClick={() => {
    actions?.dispatch('open-commands')
  }}><Icon name="magnifying-glass" size={16} />{!compact && <><span>Jump to…</span><kbd>{modLabel()}K</kbd></>}</button>
}
