// "New like this" (redesign §6, `NewLike`): the same setup as a session,
// in words, a first message, and where the new one works. The conversation
// is not copied. Starting goes through `useNewLikeThis`
// (`POST /api/sessions/:id/new-like-this`); a worktree whose preparation
// failed is kept and offered again, like the launcher's.
import { useEffect, useId, useRef, useState, type FormEvent } from 'react'
import { messageOf } from '../api/errors'
import { useClient } from '../app-client'
import type { HatItem, HostItem, SessionDetail } from '../generated/protocol'
import { useNewLikeThis } from '../hooks/useNewLikeThis'
import { agentLabel, modelLabel } from '../lib/agent'
import { newSessionHref } from '../lib/start'
import { Link } from '../router'
import { sessionPath } from './SessionRow'
import { HatChip, Icon, useModalLayer } from './ui'
import '../styles/launch.css'
import WhereItWorks, { PrepFailed, baseWords, modeWords, prepareAgain, projectName, removeWorktree, type PreviewState, type WorkspaceOptions } from './WhereItWorks'

const WORKTREE_PREFERENCE = 'hennery.new-like-worktree'

interface Props {
  id: string
  lifecycle: string | undefined
  onClose: () => void
  /** The source row is still the one shown (a list owner outlives its rows). */
  sourceIsCurrent?: () => boolean
}

export default function NewLikeThisDialog({ id, lifecycle, onClose, sourceIsCurrent }: Props) {
  const client = useClient()
  const dialog = useRef<HTMLDivElement>(null)
  const { trap, holdFocus } = useModalLayer(dialog)
  const titleId = useId(), formId = useId()
  const like = useNewLikeThis(id, sourceIsCurrent)
  const [detail, setDetail] = useState<SessionDetail | null>(null)
  const [managed, setManaged] = useState<{ branch?: string; base_commit?: string } | null>(null)
  const [hosts, setHosts] = useState<HostItem[]>([])
  const [hats, setHats] = useState<HatItem[]>([])
  const [prompt, setPrompt] = useState('')
  const [workspace, setWorkspace] = useState<WorkspaceOptions | null>(() => {
    try { return localStorage.getItem(WORKTREE_PREFERENCE) === 'false' ? null : { base: 'HEAD', files: [] } } catch { return { base: 'HEAD', files: [] } }
  })
  const [previewState, setPreviewState] = useState<PreviewState>({ preview: null, choice: 'HEAD', revision: 'HEAD', profileRead: true })
  const [keptBusy, setKeptBusy] = useState(false)

  useEffect(() => {
    const before = document.activeElement as HTMLElement | null
    dialog.current?.querySelector<HTMLElement>('textarea')?.focus()
    return () => { if (before?.isConnected) before.focus() }
  }, [])
  useEffect(() => {
    let live = true
    const path = `/api/sessions/${encodeURIComponent(id)}`
    void client.request<SessionDetail>('GET', path).then(got => live && got && typeof got === 'object' && 'host_id' in got && setDetail(got), () => {})
    void client.request<{ branch: string; base_commit: string } | null>('GET', `${path}/workspace`).then(got => live && got && typeof got === 'object' && 'base_commit' in got && setManaged(got), () => {})
    void client.request<HostItem[]>('GET', '/api/hosts').then(got => live && Array.isArray(got) && setHosts(got), () => {})
    void client.request<HatItem[]>('GET', '/api/hats').then(got => live && Array.isArray(got) && setHats(got), () => {})
    return () => { live = false }
  }, [client, id])

  const host = hosts.find(h => h.host_id === detail?.host_id)
  const hat = hats.find(h => h.id === detail?.hat_id)
  const ready = workspace === null || (/^[0-9a-f]{40,64}$/i.test(workspace.base) && previewState.profileRead)
  const busy = like.busy || keptBusy
  const kept = like.kept

  function submit(event: FormEvent) {
    event.preventDefault()
    if (busy || kept || !ready) return
    try { localStorage.setItem(WORKTREE_PREFERENCE, String(workspace !== null)) } catch { /* preference is optional */ }
    void like.start(workspace, prompt)
  }
  async function retry() {
    if (!kept) return
    setKeptBusy(true)
    try {
      const again = await prepareAgain(client, kept, workspace)
      if (again) { like.setKept(again); return }
      like.setKept(null)
      await like.start({ existing: kept.workspace_id }, prompt)
    } catch (error) { like.setError(messageOf(error)) } finally { setKeptBusy(false) }
  }
  async function remove() {
    if (!kept) return
    setKeptBusy(true)
    try { await removeWorktree(client, kept); like.setKept(null) } catch (error) { like.setError(messageOf(error)) } finally { setKeptBusy(false) }
  }

  const agentWord = detail ? agentLabel(detail.agent) : 'The agent'
  const sentence = kept ? 'The worktree is kept for a day, or until you start or remove it.'
    : workspace ? <>{agentWord} starts in a <b>new worktree</b>, {baseWords(previewState.choice, previewState.preview, previewState.revision, { running: lifecycle === 'active', startCommit: managed?.base_commit }, previewState.branch)}.</>
    : <>{agentWord} starts in the <b>same folder</b>{previewState.branch && <>, on <span className="t-mono"><bdi>{previewState.branch}</bdi></span></>}.</>

  return (
    <div className="overlay ns-scrim" onMouseDown={holdFocus}>
      <div ref={dialog} className="dlg ns-dlg" role="dialog" aria-labelledby={titleId} aria-modal="true" tabIndex={-1} onKeyDown={event => { if (!event.defaultPrevented) trap(event, onClose) }}>
        <header className="dlg-h">
          <h2 id={titleId} className="t-title">New like this</h2>
          <button type="button" className="btn btn-ghost btn-icon" aria-label="Close" onClick={onClose}><Icon name="x-mark" size={18} /></button>
        </header>
        <form id={formId} className="ns-body" onSubmit={submit} aria-busy={busy}>
          {kept && <PrepFailed failure={kept} busy={busy} onRetry={() => void retry()} onSkip={() => void like.start({ existing: kept.workspace_id }, prompt)} onRemove={() => void remove()} />}
          <div className="like">
            <div><Icon name="document-text" size={18} /><span>Same setup as <Link to={sessionPath(id)}><bdi>{detail?.title || 'this session'}</bdi></Link>. The conversation is not copied.</span></div>
            {detail && (
              <dl>
                <div><dt>Project</dt><dd>{hat && <HatChip colour={hat.colour}><bdi>{hat.name}</bdi></HatChip>}<bdi>{projectName(detail.cwd)}</bdi></dd></div>
                <div><dt>Host</dt><dd><bdi>{host?.name ?? detail.host_id}</bdi></dd></div>
                <div><dt>Agent</dt><dd><bdi>{agentLabel(detail.agent)}{detail.model ? `, ${modelLabel(detail.model)}` : ''}</bdi></dd></div>
                {modeWords(detail.mode) && <div><dt>Permissions</dt><dd>{modeWords(detail.mode)}</dd></div>}
              </dl>
            )}
            {detail && <Link className="btn btn-ghost btn-sm" to={newSessionHref(detail.host_id, detail.cwd, detail.agent)}>Change setup</Link>}
          </div>
          <div className="ns-ask">
            <textarea aria-label="First message, optional" placeholder="What should this one do? You can also write this later." value={prompt} disabled={busy} onChange={event => setPrompt(event.target.value)} onKeyDown={event => { if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) { event.preventDefault(); event.currentTarget.form?.requestSubmit() } }} />
          </div>
          <WhereItWorks source={{ session_id: id }} value={workspace} onChange={setWorkspace} disabled={busy || kept !== null} project={projectName(detail?.cwd)} like={{ running: lifecycle === 'active', startCommit: managed?.base_commit }} onPreview={setPreviewState} />
          {like.error && <p className="form-error" role="alert"><bdi>{like.error}</bdi></p>}
        </form>
        <footer className="ns-foot">
          <p>{sentence}</p>
          {like.busy && <span className="ui-hint" role="status">Starting session…</span>}
          <div>
            <button type="button" className="btn btn-ghost" disabled={busy} onClick={onClose}>Cancel</button>
            <button type="submit" form={formId} className="btn btn-primary" disabled={busy || kept !== null || !ready}>Start session<kbd aria-hidden="true">⌘↵</kbd></button>
          </div>
        </footer>
      </div>
    </div>
  )
}
