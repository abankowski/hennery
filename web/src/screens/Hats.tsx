// Hats (redesign 2026-12 §9): one page per hat, and its "Name, colour and
// folders" page. `/settings/hats` alone goes to the first hat; with none,
// it offers New hat. The hats are the shell's (the rail and the menu show
// the same list); a change made here shows at once and the shell reads
// the list again. Without a shell scope (gateway mode has none) they are
// read here.
import { useEffect, useState } from 'react'
import { hats as listHats, hosts as listHosts } from '../api/manage'
import { useClient } from '../app-client'
import { useSessionScope } from '../components/SessionScope'
import { Button } from '../components/ui'
import type { HatItem, PurgeResult } from '../generated/protocol'
import { count } from '../lib/manage'
import { showToast } from '../lib/toasts'
import { useResource } from '../hooks/useResource'
import { Text } from '../lib/text'
import { navigate } from '../router'
import Hat from './settings/Hat'
import HatEdit from './settings/HatEdit'
import NewHatDialog from './settings/NewHatDialog'
import { SettingsPage } from './settings/shared'

/** What a deletion left behind, kept until dismissed (sessionStorage: this
 *  tab, across reloads), so a partial outcome is not lost with a toast. */
const DELETED_KEY = 'hennery.hat-deleted'
interface Deleted { name: string; result: PurgeResult }
function readDeleted(): Deleted | null {
  try { const raw = sessionStorage.getItem(DELETED_KEY); return raw ? JSON.parse(raw) as Deleted : null } catch { return null }
}
function somethingLeft(result: PurgeResult): boolean {
  return result.unconfirmed.length > 0 || result.host_transcripts.partial > 0 || result.host_transcripts.pending > 0
}
export function DeletedSummary({ deleted, onDismiss }: { deleted: Deleted; onDismiss: () => void }) {
  const { name, result } = deleted, t = result.host_transcripts
  return <div className="ui-callout ui-callout-warn sp-deleted" role="status" aria-label={`Deleted ${name}`}>
    <div>
      <p><strong>Deleted <Text>{name}</Text>: {count(result.sessions, 'session')} and {count(result.rules, 'folder')}.</strong></p>
      {result.unconfirmed.length > 0 && <p>{count(result.unconfirmed.length, 'session')} closed when {result.unconfirmed.length === 1 ? 'its' : 'their'} host is back: {result.unconfirmed.map((id, i) => <span key={id}>{i > 0 && ', '}<Text>{id}</Text></span>)}.</p>}
      <p>Transcripts on hosts: {t.removed} removed, {t.partial} removed in part, {t.pending} still to remove{t.pending_sessions.length > 0 && <> ({t.pending_sessions.map((id, i) => <span key={id}>{i > 0 && ', '}<Text>{id}</Text></span>)})</>}.</p>
    </div>
    <Button small variant="ghost" onClick={onDismiss}>Dismiss</Button>
  </div>
}

export default function Hats({ id, edit = false, push = true }: { id?: string; edit?: boolean; push?: boolean }) {
  const client = useClient(), scope = useSessionScope()
  const [deleted, setDeleted] = useState<Deleted | null>(readDeleted)
  const dismiss = () => { sessionStorage.removeItem(DELETED_KEY); setDeleted(null) }
  const noteDeleted = (name: string, result: PurgeResult) => {
    if (!somethingLeft(result)) { showToast(`Deleted ${name}: ${count(result.sessions, 'session')} and ${count(result.rules, 'folder')}.`); return }
    const next = { name, result }
    try { sessionStorage.setItem(DELETED_KEY, JSON.stringify(next)) } catch { /* shown this once */ }
    setDeleted(next)
  }
  const own = useResource(() => scope ? Promise.resolve(null) : listHats(client), [client, scope === null])
  const hosts = useResource(() => listHosts(client), [client])
  // What was saved here, over the list, until the shell has read it again.
  const [over, setOver] = useState<Record<string, HatItem>>({})
  const listed = scope ? scope.hats : own.data
  useEffect(() => { setOver({}) }, [listed])
  const hats = listed?.map(h => over[h.id] ?? h) ?? null
  const [creating, setCreating] = useState(false)
  const hat = id ? hats?.find(h => h.id === id) : undefined
  // After a deletion the page is another hat's: its title takes the focus
  // the dialog's button had.
  const [focusTitle, setFocusTitle] = useState(false)
  useEffect(() => {
    if (!focusTitle || !hat || edit) return
    const title = document.querySelector<HTMLElement>('.sp h1')
    if (title) { title.tabIndex = -1; title.focus(); setFocusTitle(false) }
  }, [focusTitle, hat, edit])
  // No hat named: the first one, and the menu's entry for it.
  useEffect(() => { if (!id && hats?.length) navigate(`/settings/hats/${encodeURIComponent(hats[0].id)}`, { replace: true }) }, [id, hats])
  const reload = () => { if (scope) scope.reloadHats(); else own.reload() }
  const replace = (next: HatItem) => {
    setOver(o => Object.fromEntries((listed ?? []).map(h => [h.id, h.id === next.id ? next : next.default_for_new_hosts ? { ...(o[h.id] ?? h), default_for_new_hosts: false } : (o[h.id] ?? h)])))
    reload()
  }
  if (own.error || hosts.error) return <SettingsPage title="Hats"><p className="form-error" role="alert"><Text>{own.error ?? hosts.error ?? ''}</Text></p><div><Button onClick={() => { own.reload(); hosts.reload() }}>Try again</Button></div></SettingsPage>
  if (!hats || !hosts.data) return <SettingsPage title="Hats"><p role="status">Loading hats…</p></SettingsPage>
  if (!id || !hat) {
    if (id) return <SettingsPage title="Hats" lead="No hat lives at this address."><div><Button onClick={() => navigate('/settings/hats')}>Every hat</Button></div></SettingsPage>
    return <SettingsPage title="Hats" lead="A hat keeps one part of your life apart: its sessions, servers, settings and notifications.">
      <div><Button variant="primary" onClick={() => setCreating(true)}>New hat</Button></div>
      {creating && <NewHatDialog hosts={hosts.data} onCreated={next => { setCreating(false); reload(); navigate(`/settings/hats/${encodeURIComponent(next.id)}`) }} onClose={() => setCreating(false)} />}
    </SettingsPage>
  }
  if (edit) return <HatEdit hat={hat} hats={hats} hosts={hosts.data} onChanged={replace} onReload={reload} onDeleted={result => { noteDeleted(hat.name, result); reload(); setFocusTitle(true); navigate('/settings/hats') }} />
  return <Hat hat={hat} hosts={hosts.data} push={push} banner={deleted && <DeletedSummary deleted={deleted} onDismiss={dismiss} />} />
}
