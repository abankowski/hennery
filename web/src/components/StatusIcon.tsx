// A session's state as one glyph: the session list's marker (frontend spec
// §5), used by the list rows and the command palette so a session looks the
// same wherever it is named. Background work is a ring; a parked session a
// pause sign; the rest the tone's icon in the tone's colour.
import type { Marker } from '../lib/status'
import { Icon } from './ui'

const ICON = { attn: 'hand-raised', run: 'play-circle', wait: 'clock', idle: 'minus-circle', fail: 'exclamation-circle', background: 'clock' } as const

export function StatusIcon({ status, title, size = 16 }: { status: Marker; title?: string; size?: number }) {
  return <span className={'s-i sess-led led-' + status.tone} role="img" aria-label={status.label} title={title ?? status.label}>
    {status.tone === 'background' ? <span className="background-ring" aria-hidden="true" /> : status.label === 'Parked' || status.label === 'Host offline' ? <Icon name="pause" size={size} /> : <Icon name={ICON[status.tone]} size={size} />}
  </span>
}
