// The first start (redesign 2026-12 §4, board `SessionsFirst`): with no
// host paired, or no session yet, the list is a checklist of what is left.
import { Link } from '../router'
import { Icon } from './ui'

export default function FirstSteps({ hosts }: { hosts: number }) {
  const left = hosts > 0 ? 'One more step' : 'Two more steps'
  return <div className="gone first-start">
    <h2 className="first-title">{left} to your first session</h2>
    <ol className="first">
      <li className="ok"><Icon name="check-circle" size={22} /><div><strong>Hennery is set up</strong><span>You are signed in.</span></div></li>
      <li className={hosts > 0 ? 'ok' : undefined}>{hosts > 0 ? <Icon name="check-circle" size={22} /> : <i>2</i>}<div><strong>Connect a computer</strong><span>Agents run there. You need a terminal on it for one command.</span></div>{hosts === 0 && <Link to="/settings/hosts?add=1" className="btn btn-primary">Add host</Link>}</li>
      <li><i>3</i><div><strong>Start a session</strong><span>Choose a folder and say what to do.</span></div>{hosts > 0 && <Link to="/new" className="btn btn-primary">New session</Link>}</li>
    </ol>
  </div>
}
