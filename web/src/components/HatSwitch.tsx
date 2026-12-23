// The one hat switch (redesign 2026-12 §1): "All", then one letter per hat
// in its colour, the chosen hat by its full name, and an orange count of
// what waits in each hat. The hats are the server's; the app never
// computes a session's hat. In the rail it is a row; a collapsed rail shows
// one button that opens the same choices as a menu; a phone puts the row
// under the page header.
import { useEffect, useRef, useState } from 'react'
import type { HatItem } from '../generated/protocol'
import { useAccentStyle } from '../lib/theme'
import { Icon } from './ui'

interface Props {
  hats: readonly HatItem[] | null
  /** The selected hat's id, `''` for every hat. */
  hat: string
  onHat: (hat: string) => void
  /** How many sessions wait on you, per hat id. */
  waiting?: ReadonlyMap<string, number>
  /** How many sessions the list shows per hat id, `''` for every hat; only the rail knows. */
  sessions?: ReadonlyMap<string, number>
  /** The list is partial: the session counts are of what is shown. */
  partial?: boolean
  /** The group's accessible name; the rail's switch says "Show hat". */
  label?: string
  /** `menu`: one button, the choices in a popover (the collapsed rail). */
  layout?: 'row' | 'menu'
  className?: string
}

/** A hat's letter: the first letter of its name, as the design draws it. */
export function hatLetter(name: string): string {
  const first = [...name.trim()][0] ?? '?'
  return first.toLocaleUpperCase()
}

export function HatLetter({ name, colour, small = false }: { name: string; colour?: string; small?: boolean }) {
  const style = useAccentStyle(colour)
  return <i className={'ui-hat-letter hn-accent-scope' + (small ? ' small' : '')} style={style} title={name} aria-hidden="true">{hatLetter(name)}</i>
}

// The name is the accessible name; the counts are the description (title).
function describe(name: string, count: number, sessions: number | undefined, partial: boolean): string {
  if (sessions !== undefined) return `${name} · ${sessions} ${sessions === 1 ? 'session' : 'sessions'}${partial ? ' shown' : ''} · ${count} need you`
  return count > 0 ? `${name} · ${count} ${count === 1 ? 'needs' : 'need'} you` : name
}

function Choice({ id, name, colour, pressed, count, sessions, partial, full, onPick }: { id: string; name: string; colour?: string; pressed: boolean; count: number; sessions?: number; partial: boolean; full: boolean; onPick: (id: string) => void }) {
  const style = useAccentStyle(colour)
  return <button type="button" className={'hsw-b' + (id ? ' hn-accent-scope' : '')} style={id ? style : undefined} aria-pressed={pressed} aria-label={name} title={describe(name, count, sessions, partial)} onClick={() => onPick(id)}>
    {id && (pressed || full) && <span className="ui-hat-swatch" aria-hidden="true" />}
    {!id ? <bdi>{full || pressed ? 'All hats' : 'All'}</bdi> : pressed || full ? <bdi>{name}</bdi> : <i aria-hidden="true">{hatLetter(name)}</i>}
    {count > 0 && <b aria-hidden="true">{count}</b>}
  </button>
}

export default function HatSwitch({ hats, hat, onHat, waiting, sessions, partial = false, label = 'Hat', layout = 'row', className = '' }: Props) {
  const [open, setOpen] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open) return
    const away = (event: MouseEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false) }
    const key = (event: KeyboardEvent) => { if (event.key === 'Escape') setOpen(false) }
    document.addEventListener('mousedown', away)
    document.addEventListener('keydown', key)
    return () => { document.removeEventListener('mousedown', away); document.removeEventListener('keydown', key) }
  }, [open])
  const choices = [{ id: '', name: 'All hats', colour: undefined as string | undefined }, ...(hats ?? []).map(h => ({ id: h.id, name: h.name, colour: h.colour }))]
  const current = choices.find(c => c.id === hat) ?? choices[0]
  const currentStyle = useAccentStyle(current.colour)
  const count = (id: string) => id ? waiting?.get(id) ?? 0 : [...(waiting?.values() ?? [])].reduce((n, v) => n + v, 0)
  const pick = (id: string) => { setOpen(false); onHat(id) }
  const row = (pop: boolean) => <div className={'hsw' + (pop ? ' hsw-pop' : '') + (className ? ' ' + className : '')} role="group" aria-label={label}>
    {choices.map(c => <Choice key={c.id || '*'} id={c.id} name={c.name} colour={c.colour} pressed={hat === c.id} count={count(c.id)} sessions={sessions?.get(c.id)} partial={partial} full={pop} onPick={pick} />)}
  </div>
  if (layout !== 'menu') return row(false)
  const total = count(current.id)
  return <div className="hsw-menu-root" ref={root} style={{ position: 'relative', display: 'contents' }}>
    <button type="button" className="hsw-b hsw-menu hn-accent-scope" style={currentStyle} aria-haspopup="true" aria-expanded={open} aria-label={`${label}: ${current.name}`} title={describe(current.name, total, sessions?.get(current.id), partial)} onClick={() => setOpen(o => !o)}>
      {current.id ? <i aria-hidden="true">{hatLetter(current.name)}</i> : <Icon name="rectangle-stack" size={16} />}
      {total > 0 && <b aria-hidden="true">{total}</b>}
    </button>
    {open && row(true)}
  </div>
}
