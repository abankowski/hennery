// Skills and hooks (redesign 2026-12 §9): the Agent Skills directories the
// collector keeps and the hosts that link them for Claude Code and Codex,
// and, behind their feature, the hook sets. One skill has its own page
// (`SkillPage`). An upload, a replacement and a deletion need a fresh
// step-up, which the client asks for when refused.
import { useEffect, useRef, useState } from 'react'
import { messageOf } from '../api/errors'
import { listHookSets } from '../api/hookSets'
import { hats as listHats, hosts as listHosts } from '../api/manage'
import { createSkill, deleteSkill, listSkills, replaceSkillArchive } from '../api/skills'
import { useClient } from '../app-client'
import HookSetsPanel from '../components/HookSetsPanel'
import { Icon } from '../components/ui'
import type { HostItem } from '../generated/protocol'
import { useResource } from '../hooks/useResource'
import { fileToBase64 } from '../lib/image'
import { Text, visible } from '../lib/text'
import { Link, navigate } from '../router'
import SkillPage from './settings/SkillPage'
import { Outcome, SettingsPage } from './settings/shared'
import '../styles/connections.css'
import '../manage.css'

type Tab = 'skills' | 'hooks'

/** The hosts' names, or that there is none. */
export function hostNames(ids: string[], hosts: HostItem[] | null): string {
  const names = (hosts ?? []).filter((h) => ids.includes(h.host_id) && !h.revoked_at).map((h) => visible(h.name))
  return names.length > 0 ? names.join(', ') : 'On no host yet'
}

export default function Skills({ hookSets = false, id }: { hookSets?: boolean; id?: string }) {
  const client = useClient()
  const list = useResource(() => listSkills(client))
  const hookList = useResource(() => (hookSets ? listHookSets(client) : Promise.resolve(null)), [hookSets])
  const hats = useResource(() => listHats(client))
  const hosts = useResource(() => listHosts(client))
  const [tab, setTab] = useState<Tab>('skills')
  const [creatingHook, setCreatingHook] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  // Counts archive replacements, so the host states are read again.
  const [replaced, setReplaced] = useState(0)
  // Refs, not state: two presses in one frame both see the first.
  const working = useRef(false)
  const uploadRef = useRef<HTMLInputElement>(null)
  // The page whose title takes focus once it is shown: the list after a
  // deletion, the new skill's page after an upload.
  const [focusAt, setFocusAt] = useState<string | null>(null)
  useEffect(() => {
    if (focusAt === null || (id ?? '') !== focusAt) return
    document.querySelector<HTMLElement>('.sp h1')?.focus()
    setFocusAt(null)
  }, [focusAt, id, list.data])

  const send = async (file: File | undefined, run: (data: string) => Promise<void>) => {
    if (!file || working.current) return
    working.current = true
    setBusy(true)
    setError(null)
    try {
      await run(await fileToBase64(file))
    } catch (err) {
      setError(messageOf(err))
    } finally {
      working.current = false
      setBusy(false)
    }
  }

  const upload = (file: File | undefined) =>
    send(file, async (data) => {
      const item = await createSkill(client, data)
      list.set((prev) => [...(prev ?? []).filter((s) => s.id !== item.id), item])
      navigate(`/settings/skills/${encodeURIComponent(item.id)}`)
      setFocusAt(item.id)
    })

  const replace = (skillId: string, file: File | undefined) =>
    send(file, async (data) => {
      const next = await replaceSkillArchive(client, skillId, data)
      list.set((prev) => (prev ?? []).map((s) => (s.id === next.id ? next : s)))
      // The hosts' states were for the old archive: read them again.
      setReplaced((n) => n + 1)
    })

  const remove = async (skillId: string) => {
    await deleteSkill(client, skillId)
    list.set((prev) => (prev ?? []).filter((s) => s.id !== skillId))
    navigate('/settings/skills')
    setFocusAt('')
  }

  // The list holds the host ids: read it again after a host change.
  const hostsChanged = () => {
    void listSkills(client).then(list.set, () => {})
  }

  const errors = <Outcome error={error ?? list.error ?? hats.error ?? hosts.error ?? hookList.error} />

  if (id !== undefined) {
    return (
      <SkillPage
        skill={list.data?.find((s) => s.id === id) ?? null}
        loaded={list.data !== null}
        hats={hats.data}
        hosts={hosts.data}
        replaced={replaced}
        busy={busy}
        onReplace={(file) => void replace(id, file)}
        onDelete={() => remove(id)}
        onHostsChanged={hostsChanged}
        errors={errors}
      />
    )
  }

  const active: Tab = hookSets ? tab : 'skills'
  const uploadButton = (
    <>
      <input
        ref={uploadRef}
        type="file"
        accept=".tar.gz,.tgz"
        hidden
        aria-hidden="true"
        tabIndex={-1}
        data-testid="skill-input"
        onChange={(e) => {
          const file = e.target.files?.[0]
          e.target.value = ''
          void upload(file)
        }}
      />
      <button type="button" className="btn btn-primary" onClick={() => uploadRef.current?.click()} aria-disabled={busy}><Icon name="plus" size={16} />Upload skill</button>
    </>
  )
  const newHookButton = <button type="button" className="btn btn-primary" onClick={() => setCreatingHook(true)} aria-disabled={creatingHook}><Icon name="plus" size={16} />New hook set</button>

  return (
    <SettingsPage
      title="Skills and hooks"
      lead="Instructions your agents load when a task needs them. For Claude and Codex."
      action={active === 'skills' ? uploadButton : newHookButton}
    >
      {errors}
      {hookSets && (
        <div className="ui-tabs" role="tablist" aria-label="Catalogue">
          {([['skills', 'Skills', list.data?.length], ['hooks', 'Hooks', hookList.data?.length]] as const).map(([key, label, n]) => (
            <button key={key} type="button" role="tab" className="ui-tab" aria-selected={active === key} aria-pressed={active === key} onClick={() => setTab(key)}>
              {label}{n !== undefined && <span className="ui-count" aria-hidden="true">{n}</span>}
            </button>
          ))}
        </div>
      )}
      {active === 'skills' && (
        <>
          {list.data && list.data.length === 0 && <p className="sp-empty">No skill yet.</p>}
          {list.data && list.data.length > 0 && (
            <ul className="hlist" aria-label="Skills" aria-busy={busy}>
              {list.data.map((s) => (
                <li key={s.id} className="krow" aria-labelledby={`skill-${s.id}`}>
                  <div className="hr-id">
                    <h2 id={`skill-${s.id}`}><Text>{s.name}</Text></h2>
                    <small><Text>{s.description}</Text></small>
                  </div>
                  <span className="kr-hosts">{hostNames(s.host_ids, hosts.data)}</span>
                  <Link className="btn btn-secondary btn-sm" to={`/settings/skills/${encodeURIComponent(s.id)}`} aria-label={`Open ${visible(s.name)}`}>Open</Link>
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      {active === 'hooks' && (
        <HookSetsPanel list={hookList} hats={hats.data} hosts={hosts.data} creating={creatingHook} onCreatingChange={setCreatingHook} />
      )}
    </SettingsPage>
  )
}
