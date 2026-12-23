// Where a new session works (redesign §6): in the project's folder, or in a
// new worktree of it. The worktree choice opens its base ("Start from"), a
// drawing of what is made, a note when the folder has uncommitted changes,
// and the preparation of the copy (files to copy, a command to run), saved
// per project. The same section serves "New like this", with the source
// session's own bases.
//
// The base is pinned to a commit before Start: the host's preview resolves
// it and `value.base` carries the commit, so a start cannot drift from what
// the form showed. The preview also tells the folder's branch and whether it
// is dirty, which the folder card and the note show.
import { useEffect, useId, useRef, useState } from 'react'
import ConfirmDialog from './ConfirmDialog'
import { ApiFailure, messageOf } from '../api/errors'
import { useClient } from '../app-client'
import type { WorkspacePreparationFailure } from '../generated/protocol'
import { Icon } from './ui'

export interface WorkspaceOptions { base: string; files: string[]; command?: string }
/** The folder a worktree is made from: a host and a path, or a session's own. */
export type WorkspaceSource = { host_id?: string; cwd?: string; session_id?: string }
/** What the host says about a base and the folder (`POST /api/workspace-preview`). */
export interface WorkspacePreview { base_commit: string; branch?: string; base_ref?: string | null; dirty?: boolean }
/** A saved preparation (`GET /api/workspace-profile`). */
export interface PreparationProfile { files: string[]; command?: string | null }

/** "New like this": the source session's bases. */
export interface LikeSource {
  /** The source session is still running: both would change the same files. */
  running: boolean
  /** The commit the source session's own worktree started from, if it had one. */
  startCommit?: string
  startBranch?: string
}

export type BaseChoice = 'remote-default' | 'HEAD' | 'start' | 'custom'

export const COMMIT = /^[0-9a-f]{40,64}$/i
export const PREVIEW_DELAY_MS = 300

interface Props {
  value: WorkspaceOptions | null
  onChange: (value: WorkspaceOptions | null) => void
  source: WorkspaceSource
  like?: LikeSource
  /** Sessions working in the folder now (the folder card warns of them). */
  others?: number
  /** The project's name, for the saved preparation's words. */
  project?: string
  disabled?: boolean
  /** Tells the parent what the host said of the folder and the chosen base. */
  onPreview?: (state: PreviewState) => void
}
/** The folder's branch, and the chosen base with its resolution. */
export interface PreviewState {
  preview: WorkspacePreview | null; choice: BaseChoice; revision: string; branch?: string
  /** Whether the project's saved preparation has been read (or there is none to read): a start waits for it. */
  profileRead: boolean
}

function sourceKey(source: WorkspaceSource): string {
  if (!(source.session_id || (source.host_id && source.cwd))) return ''
  return new URLSearchParams(Object.entries(source).filter((entry): entry is [string, string] => typeof entry[1] === 'string')).toString()
}

export default function WhereItWorks({ value, onChange, source, like, others = 0, project, disabled, onPreview }: Props) {
  const client = useClient()
  const current = useRef(value)
  current.current = value
  const ids = { where: useId(), base: useId(), custom: useId(), command: useId(), file: useId() }
  const key = sourceKey(source)
  const [choice, setChoice] = useState<BaseChoice>(() => (value && value.base !== 'HEAD' && !COMMIT.test(value.base) ? 'custom' : 'HEAD'))
  const [revision, setRevision] = useState(value?.base ?? 'HEAD')
  const [retry, setRetry] = useState(0)
  const [preview, setPreview] = useState<WorkspacePreview | null>(null)
  const [previewError, setPreviewError] = useState<string | null>(null)
  const [folder, setFolder] = useState<{ branch?: string; dirty?: boolean } | null>(null)
  const [profile, setProfile] = useState<PreparationProfile | null>(null)
  /** The source whose saved preparation is in `value`; another source's is never kept. */
  const [profileFor, setProfileFor] = useState<string | null>(null)
  const [editing, setEditing] = useState(false)
  const [newFile, setNewFile] = useState('')
  const [notice, setNotice] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  const worktree = value !== null

  // The saved preparation of the project, once a worktree is wanted there.
  // Another project's files and command never carry over: they are dropped
  // the moment the source changes, and the answer is applied even when it
  // is empty. Until it arrives, `profileRead` holds a start back.
  const profileRead = !worktree || !key || profileFor === key
  // While it is on its way nothing of it can be edited, so the answer
  // overwrites nothing typed meanwhile.
  const reading = worktree && key !== '' && profileFor !== key
  const locked = disabled || reading
  useEffect(() => {
    if (!worktree || !key) return
    setProfile(null)
    setProfileFor(null)
    setEditing(false)
    if (current.current && (current.current.files.length || current.current.command)) onChange({ ...current.current, files: [], command: undefined })
    let live = true
    void client.request<PreparationProfile>('GET', `/api/workspace-profile?${key}`).then(got => {
      if (!live || !Array.isArray(got.files)) return
      setProfile(got)
      if (current.current) onChange({ ...current.current, files: got.files, command: got.command ?? undefined })
    }).catch(() => { if (live) setNotice('The saved preparation could not be read.') })
      .finally(() => { if (live) setProfileFor(key) })
    return () => { live = false }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, key, worktree])

  // The chosen base, pinned to a commit; the folder's branch and state come
  // with every answer, so the folder card knows them too.
  const wanted = worktree ? (choice === 'start' ? like?.startCommit ?? 'HEAD' : revision) : 'HEAD'
  useEffect(() => {
    setPreview(null)
    setPreviewError(null)
    if (!key) { setFolder(null); return }
    if (worktree && current.current && current.current.base !== wanted) onChange({ ...current.current, base: wanted })
    // A branch or commit not named yet is nothing to ask the host about.
    if (worktree && wanted.trim() === '') return
    let live = true
    const timer = setTimeout(() => {
      void client.request<WorkspacePreview>('POST', '/api/workspace-preview', { ...source, base: wanted }).then(result => {
        if (!live) return
        if (!COMMIT.test(result.base_commit ?? '')) throw new Error('The host returned no valid commit. Update the host and retry.')
        setFolder({ branch: result.branch, dirty: result.dirty })
        if (!worktree) return
        setPreview(result)
        if (current.current) onChange({ ...current.current, base: result.base_commit })
      }).catch(error => {
        if (!live) return
        if (!worktree) return
        setPreviewError(messageOf(error))
      })
    }, PREVIEW_DELAY_MS)
    return () => { live = false; clearTimeout(timer) }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, key, worktree, wanted, retry])
  const branchNow = folder?.branch
  useEffect(() => { onPreview?.({ preview, choice, revision, branch: branchNow, profileRead }) }, [preview, choice, revision, branchNow, profileRead, onPreview])

  function chooseWorktree(on: boolean) {
    if (on === worktree) return
    if (on) {
      setChoice('HEAD'); setRevision('HEAD')
      onChange({ base: 'HEAD', files: profile?.files ?? [], command: profile?.command ?? undefined })
    } else onChange(null)
  }
  function chooseBase(next: BaseChoice) {
    setChoice(next)
    const base = next === 'remote-default' ? 'remote-default' : next === 'HEAD' ? 'HEAD' : next === 'start' ? like?.startCommit ?? 'HEAD' : ''
    setRevision(base)
    if (value) onChange({ ...value, base })
  }

  const files = value?.files ?? []
  const command = value?.command ?? ''
  const prepared = files.length > 0 || command !== ''
  const summaryParts = [files.length ? <>Copies {files.map((file, i) => <span key={file}>{i > 0 && (i === files.length - 1 ? ' and ' : ', ')}<code>{file}</code></span>)}</> : null, command ? <>runs <code>{command}</code></> : null].filter(Boolean)
  const branch = branchNow
  const short = (commit: string | undefined) => commit ? commit.slice(0, 7) : ''
  const baseName = choice === 'remote-default' ? preview?.base_ref ?? 'origin' : choice === 'start' ? like?.startBranch ?? short(like?.startCommit) : choice === 'HEAD' ? preview?.base_ref ?? branch ?? 'HEAD' : revision || '…'
  const commit = preview?.base_commit

  async function saveProfile() {
    if (!value || !key) return
    setSaving(true)
    try {
      await client.request('PUT', `/api/workspace-profile?${key}`, { files: value.files, command: value.command ?? null })
      setProfile({ files: value.files, command: value.command ?? null })
      setNotice(null)
      setEditing(false)
    } catch (error) {
      setNotice(error instanceof ApiFailure ? error.message : messageOf(error))
    } finally { setSaving(false) }
  }

  return (
    <section className="ns ns-where">
      <div className="ns-h"><h3 id={ids.where}>Where it works</h3></div>
      <div className="picks" role="radiogroup" aria-labelledby={ids.where}>
        <label className={'pick' + (!worktree ? ' on' : '')}>
          <input type="radio" name={ids.where} checked={!worktree} disabled={disabled} aria-labelledby={`${ids.where}-folder`} aria-describedby={`${ids.where}-folder-d`} onChange={() => chooseWorktree(false)} />
          <span className="pick-b">
            <span className="pick-t"><span id={`${ids.where}-folder`}>{like ? 'In the same folder' : 'In the folder'}</span>
              {like?.running && <span className="pick-w"><Icon name="exclamation-triangle" size={14} />That session is still running</span>}
              {!like && others > 0 && <span className="pick-w"><Icon name="exclamation-triangle" size={14} />{others === 1 ? '1 session is working here' : `${others} sessions are working here`}</span>}
            </span>
            <span className="pick-d" id={`${ids.where}-folder-d`}>{like ? 'Both sessions change the same files.' : <>Same files as you and other sessions there.{branch && <> On <span className="t-mono"><bdi>{branch}</bdi></span> now.</>}</>}</span>
          </span>
        </label>
        <label className={'pick' + (worktree ? ' on' : '')}>
          <input type="radio" name={ids.where} checked={worktree} disabled={disabled} aria-labelledby={`${ids.where}-tree`} aria-describedby={`${ids.where}-tree-d`} onChange={() => chooseWorktree(true)} />
          <span className="pick-b">
            <span className="pick-t" id={`${ids.where}-tree`}>In a new worktree</span>
            <span className="pick-d" id={`${ids.where}-tree-d`}>A separate copy on a new branch. Nothing it does touches your folder.</span>
          </span>
        </label>
        {worktree && value && (
          <div className="wt">
            <div className="wt-l" id={ids.base}>Start from</div>
            <div className="bases" role="radiogroup" aria-labelledby={ids.base}>
              {like ? <>
                <BaseOption name={ids.base} on={choice === 'HEAD'} disabled={disabled} onChoose={() => chooseBase('HEAD')} label="Where that session is now" mono={choice === 'HEAD' ? preview?.base_ref ?? branch : branch} />
                {like.startCommit && <BaseOption name={ids.base} on={choice === 'start'} disabled={disabled} onChoose={() => chooseBase('start')} label="Where that session started" mono={`${like.startBranch ?? 'commit'} at ${short(like.startCommit)}`} />}
                <BaseOption name={ids.base} on={choice === 'remote-default'} disabled={disabled} onChoose={() => chooseBase('remote-default')} label="Latest from origin" mono={choice === 'remote-default' ? preview?.base_ref ?? undefined : undefined} />
              </> : <>
                <BaseOption name={ids.base} on={choice === 'remote-default'} disabled={disabled} onChoose={() => chooseBase('remote-default')} label="Latest from origin" mono={choice === 'remote-default' ? preview?.base_ref ?? undefined : undefined} />
                <BaseOption name={ids.base} on={choice === 'HEAD'} disabled={disabled} onChoose={() => chooseBase('HEAD')} label="Where the folder is now" mono={branch} />
              </>}
              <BaseOption name={ids.base} on={choice === 'custom'} disabled={disabled} onChoose={() => chooseBase('custom')} label="Another branch or commit" />
            </div>
            {choice === 'custom' && (
              <label className="field ns-custom-base">
                <span className="field-label" id={ids.custom}>Branch or commit</span>
                <input className="text-input t-mono" aria-labelledby={ids.custom} value={revision} disabled={disabled} spellCheck={false} autoComplete="off" onChange={event => { setRevision(event.target.value); onChange({ ...value, base: event.target.value }) }} />
              </label>
            )}
            <div className="flow" role="img" aria-label={commit ? `From ${baseName} at ${short(commit)} to a new branch` : 'From the chosen base to a new branch'}>
              <span className="flow-a"><Icon name="code-bracket" size={16} /><span><b><bdi>{baseName}</bdi></b><small className="t-mono">{short(commit)}</small></span></span>
              <i />
              <span className="flow-b"><Icon name="plus-circle" size={16} /><span><b>New branch, named by Hennery</b><small>In its own folder</small></span></span>
            </div>
            {!key && <p className="ns-note" role="status"><Icon name="information-circle" size={16} /><span>Choose a project to resolve the base.</span></p>}
            {key && wanted.trim() === '' && <p className="ns-note" role="status"><Icon name="information-circle" size={16} /><span>Name the branch or commit to start from.</span></p>}
            {key && wanted.trim() !== '' && !preview && !previewError && <p className="ns-note" role="status"><Icon name="clock" size={16} /><span>Resolving the base…</span></p>}
            {previewError && <div className="ns-note ns-note-fail" role="alert"><Icon name="exclamation-circle" size={16} /><span>Could not resolve the base: <bdi>{previewError}</bdi> <button type="button" className="btn btn-ghost btn-sm" onClick={() => setRetry(count => count + 1)}>Retry</button></span></div>}
            {like ? <p className="ns-note"><Icon name="information-circle" size={16} /><span>You get its last commit. Changes it has not committed stay in its folder.</span></p>
              : folder?.dirty && <p className="ns-note"><Icon name="information-circle" size={16} /><span>Uncommitted changes stay in the folder. The agent will not see them.</span></p>}
            {reading ? (
              <div className="prep">
                <span><Icon name="clock" size={16} />Reading the saved preparation…</span>
                <button type="button" className="btn btn-ghost btn-sm" disabled>Get the copy ready</button>
              </div>
            ) : !editing && prepared ? (
              <div className="prep">
                <span><Icon name="check-circle" size={16} />{summaryParts.map((part, i) => <span key={i}>{i > 0 && ' and '}{part}</span>)} first</span>
                <button type="button" className="btn btn-ghost btn-sm" disabled={locked} onClick={() => setEditing(true)}>Change</button>
              </div>
            ) : !editing ? (
              <div className="prep">
                <span><Icon name="information-circle" size={16} />Nothing is copied or run first.</span>
                <button type="button" className="btn btn-ghost btn-sm" disabled={locked} onClick={() => setEditing(true)}>Get the copy ready</button>
              </div>
            ) : (
              <div className="prep prep-o" role="group" aria-label="Get the copy ready">
                <div className="ns-h"><h4>Get the copy ready</h4>{profile && (profile.files.length || profile.command) ? <span>Saved for <bdi>{project ?? 'this project'}</bdi>. Used each time.</span> : <span>Only for this start, until you save it.</span>}</div>
                <div className="field">
                  <span className="field-label" id={ids.file}>Files to copy</span>
                  <div className="files">
                    {files.map(file => <span key={file} className="file"><code>{file}</code><button type="button" className="btn btn-ghost btn-icon" aria-label={`Remove ${file}`} disabled={locked} onClick={() => onChange({ ...value, files: files.filter(f => f !== file) })}><Icon name="x-mark" size={14} /></button></span>)}
                    <input className="text-input t-mono ns-file-input" aria-labelledby={ids.file} placeholder="path/in/the/project" value={newFile} disabled={locked} spellCheck={false} autoComplete="off" onChange={event => setNewFile(event.target.value)} onKeyDown={event => { if (event.key === 'Enter') { event.preventDefault(); addFile() } }} />
                    <button type="button" className="btn btn-ghost btn-sm" disabled={locked || newFile.trim() === ''} onClick={addFile}><Icon name="plus" size={14} />Add file</button>
                  </div>
                  <span className="ui-hint">For files that are not in Git.</span>
                </div>
                <div className="field">
                  <label className="field-label" htmlFor={ids.command}>Command to run</label>
                  <input id={ids.command} className="text-input t-mono" value={command} disabled={locked} spellCheck={false} autoComplete="off" placeholder="npm ci" onChange={event => onChange({ ...value, command: event.target.value || undefined })} />
                  <span className="ui-hint">Up to 90 seconds. If it fails, the agent does not start. You confirm it is you before it runs.</span>
                </div>
                <div className="prep-actions">
                  {key && <button type="button" className="btn btn-secondary btn-sm" disabled={locked || saving} onClick={() => void saveProfile()}>{saving ? 'Saving…' : `Save for ${project ?? 'this project'}`}</button>}
                  <button type="button" className="btn btn-ghost btn-sm" disabled={locked} onClick={() => setEditing(false)}>Done</button>
                </div>
              </div>
            )}
            {notice && <p className="ns-note" role="status"><Icon name="information-circle" size={16} /><span>{notice}</span></p>}
          </div>
        )}
      </div>
    </section>
  )
  function addFile() {
    const file = newFile.trim()
    if (!file || !value) return
    if (!files.includes(file)) onChange({ ...value, files: [...files, file] })
    setNewFile('')
  }
}

function BaseOption({ name, on, disabled, onChoose, label, mono }: { name: string; on: boolean; disabled?: boolean; onChoose: () => void; label: string; mono?: string }) {
  const id = useId()
  return (
    <label className={'base' + (on ? ' on' : '')}>
      <input type="radio" name={name} checked={on} disabled={disabled} aria-labelledby={id} onChange={onChoose} />
      <span id={id}>{label}</span>
      <span className="t-mono">{mono && <bdi>{mono}</bdi>}</span>
    </label>
  )
}

/** The sentence the footer says of a worktree start's base. */
export function baseWords(choice: BaseChoice, preview: WorkspacePreview | null, revision: string, like?: LikeSource, branch?: string) {
  const mono = (text: string) => <span className="t-mono"><bdi>{text}</bdi></span>
  if (choice === 'remote-default') return <>from the latest {mono(preview?.base_ref ?? 'origin')}</>
  if (choice === 'start') return <>from where that session started{like?.startCommit ? <> ({mono(`${like.startBranch ?? 'commit'} at ${like.startCommit.slice(0, 7)}`)})</> : null}</>
  if (choice === 'custom') return revision ? <>from {mono(revision)}</> : <>from a branch or commit you name</>
  const name = preview?.base_ref ?? branch
  if (like) return <>from the last commit of {name ? mono(name) : 'that session'}</>
  return <>from where the folder is now{name ? <> ({mono(name)})</> : null}</>
}

/** The worktree is ready, but its preparation failed: what to do with it.
 *  Removing it asks first: the files in it go. */
export function PrepFailed({ failure, busy, onRetry, onSkip, onRemove }: { failure: WorkspacePreparationFailure; busy: boolean; onRetry: () => void; onSkip: () => void; onRemove: () => Promise<void> }) {
  const [showOutput, setShowOutput] = useState(false)
  const [removing, setRemoving] = useState(false)
  // The command's exit code is in the heading already; anything else that
  // stopped the preparation (a file it could not copy, a timeout) is said.
  const exitOnly = failure.command != null && /^preparation command failed/.test(failure.error)
  return (
    <div className="ui-callout ui-callout-fail prep-failed" role="alert">
      <Icon name="exclamation-circle" size={18} />
      <div>
        <p><strong>The worktree is ready, but {failure.command ? <code>{failure.command}</code> : 'getting it ready'} failed{failure.exit_code != null ? ` (exit code ${failure.exit_code})` : ''}.</strong></p>
        <p>The agent did not start. Your message is still here.</p>
        {!exitOnly && <p><bdi>{failure.error}</bdi></p>}
        {failure.output && <p><button type="button" className="btn btn-ghost btn-sm" aria-expanded={showOutput} onClick={() => setShowOutput(on => !on)}>{showOutput ? 'Hide what it said' : 'What it said'}</button></p>}
        {showOutput && failure.output && <pre className="prep-output"><bdi>{failure.output}</bdi></pre>}
        <div className="prep-failed-actions">
          <button type="button" className="btn btn-secondary" disabled={busy} onClick={onRetry}>Run it again</button>
          <button type="button" className="btn btn-secondary" disabled={busy} onClick={onSkip}>Start without it</button>
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => setRemoving(true)}>Remove the worktree</button>
        </div>
      </div>
      {removing && (
        <ConfirmDialog title="Remove the worktree?" confirm="Remove the worktree" danger action={onRemove} onClose={() => setRemoving(false)}>
          <p>Every file in <bdi><code>{failure.root}</code></bdi> goes: what the preparation copied in, and anything changed there. This cannot be undone. The branch <bdi><code>{failure.branch}</code></bdi> is kept.</p>
        </ConfirmDialog>
      )}
    </div>
  )
}

/** The kept worktree's `workspace_prep_failed` refusal, if a start was one. */
export function preparationFailure(error: unknown): WorkspacePreparationFailure | null {
  return error instanceof ApiFailure && error.code === 'workspace_prep_failed' && error.workspace ? error.workspace : null
}

/** Run the preparation again on the kept worktree. Resolves to `null` once
 *  it is prepared, or to the new failure; other refusals throw. */
export async function prepareAgain(client: import('../api/client').Client, failure: WorkspacePreparationFailure, workspace: WorkspaceOptions | null): Promise<WorkspacePreparationFailure | null> {
  try {
    await client.request('POST', `/api/workspaces/${encodeURIComponent(failure.workspace_id)}/prepare`, { files: workspace?.files ?? [], command: workspace?.command ?? failure.command ?? null })
    return null
  } catch (error) {
    const again = preparationFailure(error)
    if (again) return again
    throw error
  }
}

/** Remove the kept worktree (a step-up confirms it is you). */
export async function removeWorktree(client: import('../api/client').Client, failure: WorkspacePreparationFailure): Promise<void> {
  await client.request('POST', `/api/workspaces/${encodeURIComponent(failure.workspace_id)}/discard`)
}

/** The last part of a path: the project's name. */
export function projectName(path: string | undefined): string {
  if (!path) return ''
  const parts = path.split('/').filter(Boolean)
  return parts[parts.length - 1] ?? path
}

/** What a permission mode means, in words. */
export function modeWords(mode: string | undefined): string | undefined {
  if (!mode) return undefined
  switch (mode) {
    case 'default': case 'ask': return 'Asks before acting'
    case 'bypass': case 'bypassPermissions': case 'yolo': return 'Acts without asking'
    case 'acceptEdits': case 'auto-edit': return 'Edits without asking'
    case 'plan': return 'Plans before acting'
    default: return mode
  }
}
