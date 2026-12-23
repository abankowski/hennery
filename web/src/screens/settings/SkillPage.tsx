// One skill (redesign 2026-12 `SkillOpen`): the hosts that link it, each
// with what it last reported, and what the skill says; replacing its
// archive and deleting it, each behind a fresh step-up the client asks for
// when refused.
import { useRef, useState, type ReactNode } from 'react'
import { skill as readSkill } from '../../api/skills'
import { useClient } from '../../app-client'
import ConfirmDialog from '../../components/ConfirmDialog'
import Markdown from '../../components/Markdown'
import SkillHosts from '../../components/SkillHosts'
import type { HatItem, HostItem, SkillItem } from '../../generated/protocol'
import { useResource } from '../../hooks/useResource'
import { Text, visible } from '../../lib/text'
import { Group, Outcome, SettingsPage } from './shared'

interface Props {
  /** `null` while the list loads, or when no skill has this id. */
  skill: SkillItem | null
  loaded: boolean
  hats: HatItem[] | null
  hosts: HostItem[] | null
  /** Counts archive replacements, so the host states are read again. */
  replaced: number
  busy: boolean
  onReplace: (file: File | undefined) => void
  onDelete: () => Promise<void>
  onHostsChanged: () => void
  errors: ReactNode
}

const CRUMB = { to: '/settings/skills', label: 'Skills and hooks' }

export default function SkillPage({ skill, loaded, hats, hosts, replaced, busy, onReplace, onDelete, onHostsChanged, errors }: Props) {
  const client = useClient()
  const id = skill?.id ?? null
  const detail = useResource(() => (id ? readSkill(client, id) : Promise.resolve(null)), [id, replaced])
  const [deleting, setDeleting] = useState(false)
  const replaceRef = useRef<HTMLInputElement>(null)

  if (!skill) {
    return (
      <SettingsPage title={loaded ? 'No such skill' : 'Skill'} crumb={{ ...CRUMB, here: loaded ? 'Not found' : '…' }}>
        {errors}
        {loaded ? <p className="sp-empty">This skill is gone, or the address is wrong.</p> : <p role="status">Reading…</p>}
      </SettingsPage>
    )
  }

  return (
    <SettingsPage
      label={visible(skill.name)}
      className="skill-page"
      crumb={{ ...CRUMB, here: visible(skill.name) }}
      title={<Text>{skill.name}</Text>}
      lead={<Text>{skill.description}</Text>}
    >
      {errors}
      <Group title="Where it is installed" hint="Sessions started after a change get it.">
        <SkillHosts key={skill.id} skillId={skill.id} hosts={hosts} hats={hats} refresh={replaced} onChanged={onHostsChanged} />
      </Group>
      <Group title="What it says" hint={<>Content <code>{skill.content_hash.slice(0, 12)}</code></>}>
        <Outcome error={detail.error} />
        {detail.data && <div className="md"><Markdown>{detail.data.skill_md}</Markdown></div>}
        {!detail.data && !detail.error && <p className="sp-outcome" role="status">Reading…</p>}
      </Group>
      <input
        ref={replaceRef}
        type="file"
        accept=".tar.gz,.tgz"
        hidden
        aria-hidden="true"
        tabIndex={-1}
        data-testid="skill-replace-input"
        onChange={(e) => {
          const file = e.target.files?.[0]
          e.target.value = ''
          onReplace(file)
        }}
      />
      <div className="sp-actions">
        <button type="button" className="btn btn-secondary" onClick={() => replaceRef.current?.click()} aria-disabled={busy}>Replace with a new file</button>
        <button type="button" className="btn btn-danger" onClick={() => setDeleting(true)}>Delete skill</button>
      </div>
      {deleting && (
        <ConfirmDialog
          title={`Delete ${visible(skill.name)}?`}
          confirm="Delete"
          danger
          action={onDelete}
          onClose={() => setDeleting(false)}
          returnFocus={() => document.querySelector<HTMLElement>('.sp h1')}
        >
          <p>It goes from the catalogue, and hosts unlink it.</p>
        </ConfirmDialog>
      )}
    </SettingsPage>
  )
}
