import { useEffect, useState, useRef } from 'react'
import './WorkspaceOptions.css'
import { messageOf } from '../api/errors'
import { useClient } from '../app-client'
export interface WorkspaceOptions { base: string; files: string[]; command?: string }
export default function WorkspaceOptionsEditor({ value, onChange, source }: { value: WorkspaceOptions | null; onChange: (value: WorkspaceOptions | null) => void; source?: { host_id?: string; cwd?: string; session_id?: string } }) {
  const current = useRef(value)
  current.current = value
  const client = useClient()
  const [selection, setSelection] = useState(value?.base === 'HEAD' ? 'HEAD' : 'custom')
  const [revision, setRevision] = useState(value?.base ?? 'HEAD')
  const [retry, setRetry] = useState(0)
  const [previewError, setPreviewError] = useState<string | null>(null)
  const [preview, setPreview] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const key = source && (source.session_id || (source.host_id && source.cwd)) ? new URLSearchParams(Object.entries(source).filter((entry): entry is [string, string] => typeof entry[1] === 'string')).toString() : ''
  useEffect(() => {
    if (!value || !key) return
    let live = true
    void client.request<{ files: string[]; command?: string }>('GET', `/api/workspace-profile?${key}`).then(profile => {
      if (live && Array.isArray(profile.files)) current.current && onChange({ ...current.current, files: profile.files, command: profile.command ?? undefined })
    }).catch(() => { if (live) setNotice('Saved preparation profile unavailable.') })
    return () => { live = false }
  }, [client, key, value !== null])
  useEffect(() => {
    setPreview(null)
    setPreviewError(null)
    if (!value || !key) return
    if (value.base !== revision) onChange({ ...value, base: revision })
    let live = true
    const timer = setTimeout(() => {
      void client.request<{ base_commit: string }>('POST', '/api/workspace-preview', { ...source, base: revision }).then(result => {
        if (!/^[0-9a-f]{40,64}$/i.test(result.base_commit ?? '')) throw new Error('The host returned no valid commit. Update the host and retry.')
        if (live && typeof result.base_commit === 'string') { setPreview(result.base_commit); current.current && onChange({ ...current.current, base: result.base_commit }) }
      }).catch(error => { if (live) setPreviewError(messageOf(error)) })
    }, 300)
    return () => { live = false; clearTimeout(timer) }
  }, [client, key, value !== null, revision, retry])
  return <fieldset className="workspace-options">
    <legend>Workspace</legend>
    <label><input type="checkbox" checked={value !== null} onChange={event => { setSelection('HEAD'); setRevision('HEAD'); onChange(event.target.checked ? { base: 'HEAD', files: [] } : null) }} /> Create a new worktree</label>
    {value ? <>
      <label className="field">Start from<select aria-label="Start from" className="input" value={selection} onChange={event => {
        const choice = event.target.value
        const base = choice === 'custom' ? '' : choice
        setSelection(choice); setRevision(base); onChange({ ...value, base })
      }}>
        <option value="HEAD">Current commit in the source workspace</option>
        <option value="remote-default">Latest remote commit on the default branch</option>
        <option value="custom">Another branch or commit</option>
      </select></label>
      {selection === 'custom' && <label className="field">Base branch or commit<input className="input" value={revision} onChange={event => { setRevision(event.target.value); onChange({ ...value, base: event.target.value }) }} /></label>}
      {!key && <p role="status">Choose a directory to resolve the selected commit.</p>}
      {key && !preview && !previewError && <p role="status">Resolving the selected commit…</p>}
      {previewError && <div role="alert"><p>Could not resolve the selected commit: {previewError}</p><button className="btn btn-secondary" type="button" onClick={() => setRetry(count => count + 1)}>Retry preview</button></div>}
      {preview && <p>Resolved base commit: <bdi>{preview}</bdi></p>}
      <p>The selected committed revision is checked out on a new branch. Uncommitted changes are left in the source workspace.</p>
      <details><summary>Environment preparation (optional)</summary>
      <label className="field">Preparation files (one relative path per line)<textarea className="input" rows={3} value={value.files.join('\n')} onChange={event => onChange({ ...value, files: event.target.value.split('\n').filter(Boolean) })} /></label>
      <label className="field">Preparation command (optional)<input className="input" value={value.command ?? ''} onChange={event => onChange({ ...value, command: event.target.value || undefined })} /></label>
      <p>Only these local files are copied. Existing checked-in files and symlinks are refused. Preparation failure prevents the agent from starting.</p>
      {key && <button className="btn btn-secondary" type="button" onClick={() => { void client.request('PUT', `/api/workspace-profile?${key}`, { files: value.files, command: value.command ?? null }).then(() => setNotice('Preparation profile saved for this project.')).catch(() => setNotice('Could not save preparation profile.')) }}>Save preparation profile</button>}
      </details>
      {notice && <p role="status">{notice}</p>}
    </> : <p>Uses the existing directory, including its uncommitted changes.</p>}
  </fieldset>
}
