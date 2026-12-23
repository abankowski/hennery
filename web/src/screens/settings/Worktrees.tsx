// Worktrees (redesign 2026-12 §9, `SettingsWorktrees`): the copies of a
// repository Hennery made for sessions. Those in use go on their own when
// the last session lets go; one with uncommitted files waits for a
// decision. Branches are kept either way.
import { useEffect, useState } from 'react'
import { useClient } from '../../app-client'
import ConfirmDialog from '../../components/ConfirmDialog'
import { Button, Icon } from '../../components/ui'
import { Group, SettingsPage } from './shared'

interface Workspace { id: string; root: string; branch: string; state: string; users: number }
const needsDecision = (w: Workspace) => w.state === 'blocked' && w.users === 0
/** What a worktree in use is doing. A kept one whose preparation failed
 *  waits a day for another try, or can be removed here. */
function stateWords(w: Workspace): string {
  if (w.users > 0) return `Used by ${w.users} session${w.users === 1 ? '' : 's'}`
  if (w.state === 'failed') return 'Preparation failed'
  if (w.state === 'preparing') return 'Being prepared'
  return w.state
}

export default function Worktrees() {
  const client = useClient()
  const [rows, setRows] = useState<Workspace[] | null>(null), [error, setError] = useState(false)
  const [discard, setDiscard] = useState<Workspace | null>(null)
  useEffect(() => {
    let live = true
    const read = () => { void client.request<Workspace[]>('GET', '/api/workspaces').then(value => { if (live && Array.isArray(value)) { setRows(value); setError(false) } }).catch(() => { if (live) setError(true) }) }
    read(); const timer = setInterval(read, 15000)
    return () => { live = false; clearInterval(timer) }
  }, [client])
  const waiting = (rows ?? []).filter(needsDecision), used = (rows ?? []).filter(w => !needsDecision(w))
  return <SettingsPage title="Worktrees" lead="Separate copies of a repository, so sessions do not overwrite each other. Usually there is nothing to do here.">
    {error && <p className="form-error" role="alert">The worktrees could not be read.</p>}
    {waiting.length > 0 && <Group title="Need a decision" label="Need a decision">
      {waiting.map(w => <Tree key={w.id} tree={w}><span className="ui-status ui-status-wait"><Icon name="hand-raised" size={14} />Uncommitted files</span><Button small variant="danger" className="btn-outline" onClick={() => setDiscard(w)}>Discard and remove</Button></Tree>)}
    </Group>}
    <Group title="In use" hint="Removed on their own when the last session lets go. Branches are kept." label="In use">
      {rows && used.length === 0 && <div className="sp-empty"><h3>No worktree in use</h3><p>A session that asks for a new worktree makes one here.</p></div>}
      {used.map(w => <Tree key={w.id} tree={w}><span className="sp-value">{stateWords(w)}</span>{w.state === 'failed' && w.users === 0 && <Button small variant="danger" className="btn-outline" onClick={() => setDiscard(w)}>Remove</Button>}</Tree>)}
    </Group>
    {discard && <ConfirmDialog title="Discard the files and remove the worktree?" confirm="Discard and remove" danger action={async () => {
      await client.request('POST', `/api/workspaces/${encodeURIComponent(discard.id)}/discard`)
      setRows(rows => (rows ?? []).filter(row => row.id !== discard.id))
    }} onClose={() => setDiscard(null)}><p>Every uncommitted, untracked and ignored file in <bdi><code>{discard.root}</code></bdi> goes. This cannot be undone. The branch <bdi><code>{discard.branch}</code></bdi> and the committed work are kept.</p></ConfirmDialog>}
  </SettingsPage>
}

function Tree({ tree, children }: { tree: Workspace; children: React.ReactNode }) {
  return <div className="ui-row">
    <div className="ui-row-text"><span className="ui-row-title"><bdi>{tree.branch}</bdi></span><span className="ui-row-desc sp-mono"><bdi>{tree.root}</bdi></span></div>
    <div className="ui-row-end">{children}</div>
  </div>
}
