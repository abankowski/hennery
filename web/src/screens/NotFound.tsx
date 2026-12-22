// No page at this address (redesign 2026-12 §2, board NotFound): inside the
// app shell, the bad path, "All sessions" and "Jump to…".
import { useActionSnapshot } from '../app-actions'
import { Icon } from '../components/ui'
import { Link, useLocation } from '../router'

export default function NotFound({ sessions }: { sessions: boolean }) {
  const { pathname } = useLocation()
  const actions = useActionSnapshot()
  const jump = actions?.get('open-commands')?.enabled ?? false
  return (
    <div className="gone">
      <span className="gone-i">
        <Icon name="question-mark-circle" size={24} />
      </span>
      <h1>No page here</h1>
      <p>The address may be old or mistyped.</p>
      <p className="gone-id">
        <bdi>{pathname}</bdi>
      </p>
      <div className="gone-a">
        <Link to={sessions ? '/sessions' : '/settings'} className="btn btn-primary">
          {sessions ? 'All sessions' : 'Settings'}
        </Link>
        <button type="button" className="btn btn-secondary" disabled={!jump} onClick={() => actions?.dispatch('open-commands')}>
          <Icon name="magnifying-glass" size={16} />
          Jump to…
        </button>
      </div>
    </div>
  )
}
