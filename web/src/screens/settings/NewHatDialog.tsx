// New hat (redesign 2026-12 §9, `HatNew`): a name, a colour from six or an
// own one, and one folder on a host to start with. Creating needs no
// step-up; the folder rule does, which the client asks for when refused.
import { useState, type FormEvent } from 'react'
import { messageOf } from '../../api/errors'
import { createHat, pathRules, replacePathRules } from '../../api/manage'
import { useClient } from '../../app-client'
import Dialog from '../../components/Dialog'
import { Button, Input, Select } from '../../components/ui'
import type { HatItem, HostItem } from '../../generated/protocol'
import { visible } from '../../lib/text'

/** The six colours offered; the first is a new hat's. */
export const HAT_COLOURS = ['#295eca', '#0f7b1f', '#a94c00', '#7a3fc0', '#b3261e', '#00707a'] as const

export function ColourChoice({ value, onChange }: { value: string; onChange: (colour: string) => void }) {
  const own = !HAT_COLOURS.includes(value as (typeof HAT_COLOURS)[number])
  return <div className="sp-swatches" role="group" aria-label="Colour">
    {HAT_COLOURS.map((c, i) => <button key={c} type="button" className="sp-swatch" style={{ '--c': c } as React.CSSProperties} aria-label={`Colour ${i + 1}`} aria-pressed={value === c} onClick={() => onChange(c)} />)}
    <label className="sp-own"><input type="color" aria-label="Own colour" value={own ? value : '#64748b'} onChange={e => onChange(e.target.value.toLowerCase())} />Own</label>
  </div>
}

export default function NewHatDialog({ hosts, onCreated, onClose }: { hosts: HostItem[] | null; onCreated: (hat: HatItem) => void; onClose: () => void }) {
  const client = useClient()
  const usable = (hosts ?? []).filter(h => !h.revoked_at)
  const [name, setName] = useState(''), [colour, setColour] = useState<string>(HAT_COLOURS[0])
  const [folder, setFolder] = useState(''), [hostId, setHostId] = useState(usable[0]?.host_id ?? '')
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null)
  // The hat exists, but its folder was not saved: the dialog says so and
  // opens the hat on request, so the folder can be added on its page.
  const [made, setMade] = useState<HatItem | null>(null)
  const formId = 'new-hat-form'
  const submit = async (e: FormEvent) => {
    e.preventDefault()
    if (busy || !name.trim()) return
    setBusy(true); setError(null)
    try {
      const hat = await createHat(client, { name: name.trim(), colour, mcp_source_overrides: { claude: 'managed_only' } })
      const prefix = folder.trim()
      if (prefix && hostId) {
        try {
          const read = await pathRules(client, hostId)
          await replacePathRules(client, hostId, [...read.rules.map(r => ({ prefix: r.prefix, hat_id: r.hat_id })), { prefix, hat_id: hat.id }], read.revision)
        } catch (err) {
          setError(`The hat was created, but the folder was not saved. ${messageOf(err)}`)
          setMade(hat)
          return
        }
      }
      onCreated(hat)
    } catch (err) { setError(messageOf(err)) } finally { setBusy(false) }
  }
  return <Dialog title="New hat" busy={busy} onClose={onClose} footer={made ? <Button variant="primary" onClick={() => onCreated(made)}>Open hat</Button> : <><Button variant="ghost" onClick={onClose} disabled={busy}>Cancel</Button><Button variant="primary" type="submit" form={formId} disabled={busy || !name.trim()}>Create hat</Button></>}>
    <p className="sp-dialog-lead">A hat keeps one part of your life apart: its sessions, servers, settings and notifications.</p>
    <form id={formId} className="wk-editor" onSubmit={e => void submit(e)}>
      <Input label="Name" value={name} maxLength={64} required disabled={busy || !!made} onChange={e => setName(e.target.value)} data-autofocus />
      <div className="field"><span className="field-label">Colour</span><ColourChoice value={colour} onChange={setColour} /></div>
      {usable.length > 0 && <div className="field"><span className="field-label">Folder</span>
        <div className="sp-try-row">
          <input className="text-input sp-mono" aria-label="Folder" placeholder="/home/me/projects/club" value={folder} disabled={busy} onChange={e => setFolder(e.target.value)} />
          <Select label="Host" className="sp-host-select" value={hostId} disabled={busy} onChange={e => setHostId(e.target.value)}>{usable.map(h => <option key={h.host_id} value={h.host_id}>{visible(h.name)}</option>)}</Select>
        </div>
        <span className="ui-hint">Sessions that start here get this hat. You can add more later.</span>
      </div>}
      {error && <p className="form-error" role="alert"><bdi>{error}</bdi></p>}
    </form>
  </Dialog>
}
