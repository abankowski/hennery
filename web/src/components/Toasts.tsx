// The shell's toasts (redesign 2026-12 §5, `GoneToast`): each a status
// with its text, an optional link and a way to dismiss it.
import { Link } from '../router'
import { dismissToast, useToasts } from '../lib/toasts'
import { Icon } from './ui'

export default function Toasts() {
  const toasts = useToasts()
  if (toasts.length === 0) return null
  return <div className="toasts">
    {toasts.map(toast => <div key={toast.id} className="toast" role="status">
      <span><bdi>{toast.text}</bdi>{toast.link && <> <Link to={toast.link.to}>{toast.link.label}</Link></>}</span>
      <button type="button" className="btn btn-ghost btn-icon" aria-label="Dismiss" onClick={() => dismissToast(toast.id)}><Icon name="x-mark" size={16} /></button>
    </div>)}
  </div>
}
