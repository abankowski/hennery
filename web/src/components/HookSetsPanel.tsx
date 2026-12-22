// Hook sets (redesign 2026-12 §9, Hooks tab): typed `hooks` JSON the
// collector keeps and the hosts it is assigned to, as rows; one opens
// under the list for editing, its hosts and deletion. Create, replace,
// delete and a host change need a fresh step-up, which the client asks for
// when refused.
import { useRef, useState } from 'react'
import { createHookSet, deleteHookSet, hookEvents, hookSet as readHookSet, listHookSets, replaceHookSet } from '../api/hookSets'
import { useClient } from '../app-client'
import type { HatItem, HookSetConfig, HookSetItem, HostItem } from '../generated/protocol'
import { useResource, type Resource } from '../hooks/useResource'
import { count } from '../lib/manage'
import { Text, visible } from '../lib/text'
import { hostNames } from '../screens/Skills'
import { Group, Outcome } from '../screens/settings/shared'
import ConfirmDialog from './ConfirmDialog'
import HookSetEditor from './HookSetEditor'
import HookSetHosts from './HookSetHosts'

interface Props {
  list: Resource<HookSetItem[] | null>
  hats: HatItem[] | null
  hosts: HostItem[] | null
  /** Whether the form for a new set is open; the page holds the button. */
  creating: boolean
  onCreatingChange: (creating: boolean) => void
}

export default function HookSetsPanel({ list, hats, hosts, creating, onCreatingChange }: Props) {
  const client = useClient()
  const events = useResource(() => hookEvents(client))
  const [selected, setSelected] = useState<string | null>(null)
  const detail = useResource(() => (selected ? readHookSet(client, selected) : Promise.resolve(null)), [selected])
  const [busy, setBusy] = useState(false)
  const [deleting, setDeleting] = useState<HookSetItem | null>(null)
  // A ref, not state: two presses in one frame both see the first.
  const working = useRef(false)

  const guarded = async (run: () => Promise<void>) => {
    if (working.current) return
    working.current = true
    setBusy(true)
    try {
      await run()
    } finally {
      working.current = false
      setBusy(false)
    }
  }

  const create = (name: string, hooks: HookSetConfig) =>
    guarded(async () => {
      const item = await createHookSet(client, name, hooks)
      list.set((prev) => [...(prev ?? []).filter((s) => s.id !== item.id), item])
      onCreatingChange(false)
      setSelected(item.id)
    })

  const replace = (item: HookSetItem, hooks: HookSetConfig) =>
    guarded(async () => {
      const next = await replaceHookSet(client, item.id, hooks)
      // Read the saved set back before the list changes, so the editor shows what the server holds.
      detail.set(await readHookSet(client, item.id))
      list.set((prev) => (prev ?? []).map((s) => (s.id === next.id ? next : s)))
    })

  // The list holds the host ids: read it again after a host change.
  const hostsChanged = () => {
    void listHookSets(client).then(list.set, () => {})
  }

  const current = list.data?.find((s) => s.id === selected) ?? null

  return (
    <>
      <Outcome error={events.error} />
      {list.data && list.data.length === 0 && <p className="sp-empty">No hook set yet.</p>}
      {list.data && list.data.length > 0 && (
        <ul className="hlist" aria-label="Hook sets" aria-busy={busy}>
          {list.data.map((s) => (
            <li key={s.id} className="krow" aria-labelledby={`hook-set-${s.id}`}>
              <div className="hr-id">
                <h2 id={`hook-set-${s.id}`}><Text>{s.name}</Text></h2>
                <small>{count(s.events.length, 'event')}</small>
              </div>
              <span className="kr-hosts">{hostNames(s.host_ids, hosts)}</span>
              <button type="button" className="btn btn-secondary btn-sm" aria-pressed={selected === s.id} aria-label={`Open ${visible(s.name)}`} onClick={() => { onCreatingChange(false); setSelected(selected === s.id ? null : s.id) }}>
                {selected === s.id ? 'Close' : 'Open'}
              </button>
            </li>
          ))}
        </ul>
      )}
      {creating && (
        <Group title="New hook set" hint="Hooks your hosts run in Claude Code and Codex sessions." action={<button type="button" className="btn btn-ghost btn-sm" onClick={() => onCreatingChange(false)}>Cancel</button>}>
          <div className="ui-row ui-row-stack"><HookSetEditor events={events.data?.events ?? []} onSubmit={create} busy={busy} /></div>
        </Group>
      )}
      {current && (
        <Group title={<Text>{current.name}</Text>} label="Hook set details" hint="Hosts run these hooks in sessions started after a change." foot={<button type="button" className="btn btn-danger" onClick={() => setDeleting(current)}>Delete hook set</button>}>
          <Outcome error={detail.error} />
          {detail.data && (
            <div className="ui-row ui-row-stack">
              <HookSetEditor
                key={`${current.id}:${detail.data.item.content_hash}`}
                initial={detail.data.hooks}
                events={events.data?.events ?? []}
                onSubmit={(_, hooks) => replace(current, hooks)}
                busy={busy}
              />
            </div>
          )}
          <HookSetHosts hookSetId={current.id} hosts={hosts} hats={hats} onChanged={hostsChanged} />
        </Group>
      )}
      {deleting && (
        <ConfirmDialog
          title={`Delete ${visible(deleting.name)}?`}
          confirm="Delete"
          danger
          action={async () => {
            await deleteHookSet(client, deleting.id)
            list.set((prev) => (prev ?? []).filter((s) => s.id !== deleting.id))
            setSelected(null)
          }}
          onClose={() => setDeleting(null)}
          returnFocus={() => document.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')}
        >
          <p>It goes from the catalogue, and hosts stop getting it.</p>
        </ConfirmDialog>
      )}
    </>
  )
}
