// Hats (redesign 2026-12 §9): one page per hat, and its "Name, colour and
// folders" page. `/settings/hats` alone goes to the first hat; with none,
// it offers New hat. The hats and hosts are read here; a change on a hat's
// page replaces the hat held, and tells the shell to read the hats again
// (the rail and the menu show them).
import { useEffect, useState } from 'react'
import { hats as listHats, hosts as listHosts } from '../api/manage'
import { useClient } from '../app-client'
import { useSessionScope } from '../components/SessionScope'
import { Button } from '../components/ui'
import type { HatItem } from '../generated/protocol'
import { useResource } from '../hooks/useResource'
import { Text } from '../lib/text'
import { navigate } from '../router'
import Hat from './settings/Hat'
import HatEdit from './settings/HatEdit'
import NewHatDialog from './settings/NewHatDialog'
import { SettingsPage } from './settings/shared'

export default function Hats({ id, edit = false, push = true }: { id?: string; edit?: boolean; push?: boolean }) {
  const client = useClient(), scope = useSessionScope()
  const hats = useResource(() => listHats(client), [client])
  const hosts = useResource(() => listHosts(client), [client])
  const [creating, setCreating] = useState(false)
  const hat = id ? hats.data?.find(h => h.id === id) : undefined
  // No hat named: the first one, and the menu's entry for it.
  useEffect(() => { if (!id && hats.data?.length) navigate(`/settings/hats/${encodeURIComponent(hats.data[0].id)}`, { replace: true }) }, [id, hats.data])
  const replace = (next: HatItem) => {
    hats.set(prev => (prev ?? []).map(h => h.id === next.id ? next : next.default_for_new_hosts ? { ...h, default_for_new_hosts: false } : h))
    scope?.reloadHats()
  }
  if (hats.error || hosts.error) return <SettingsPage title="Hats"><p className="form-error" role="alert"><Text>{hats.error ?? hosts.error ?? ''}</Text></p><div><Button onClick={() => { hats.reload(); hosts.reload() }}>Try again</Button></div></SettingsPage>
  if (!hats.data || !hosts.data) return <SettingsPage title="Hats"><p role="status">Loading hats…</p></SettingsPage>
  if (!id || !hat) {
    if (id) return <SettingsPage title="Hats" lead="No hat lives at this address."><div><Button onClick={() => navigate('/settings/hats')}>Every hat</Button></div></SettingsPage>
    return <SettingsPage title="Hats" lead="A hat keeps one part of your life apart: its sessions, servers, settings and notifications.">
      <div><Button variant="primary" onClick={() => setCreating(true)}>New hat</Button></div>
      {creating && <NewHatDialog hosts={hosts.data} onCreated={next => { setCreating(false); hats.set(prev => [...(prev ?? []), next]); scope?.reloadHats(); navigate(`/settings/hats/${encodeURIComponent(next.id)}`) }} onClose={() => setCreating(false)} />}
    </SettingsPage>
  }
  if (edit) return <HatEdit hat={hat} hats={hats.data} hosts={hosts.data} onChanged={replace} onDeleted={() => { hats.reload(); scope?.reloadHats(); navigate('/settings/hats') }} />
  return <Hat hat={hat} hosts={hosts.data} push={push} />
}
