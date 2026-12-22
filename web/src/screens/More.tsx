// The phone's Settings menu (redesign 2026-12 §9, `SettingsPhone`): the
// same groups as the desktop menu, one row per page with a chevron.
import { LABEL, MENU_LABEL, PATH, settingsGroups, type View } from '../lib/views'
import { Link } from '../router'
import SignOut from '../components/SignOut'
import VersionInfo from '../components/VersionInfo'
import { Icon } from '../components/ui'
import { NAV_ICON } from '../components/NavigationRail'
export default function More({ views }: { views: readonly View[] }) {
  return <section className="overview more-screen"><header className="overview-head"><h1>Settings</h1></header><nav className="more-nav" aria-label="More navigation">{settingsGroups(views).map(group => <div key={group.title} className="more-group"><h2>{group.title}</h2>{group.hint && <p>{group.hint}</p>}<div className="ui-group">{group.items.map(v => <Link key={v} to={PATH[v]} className="ui-row"><Icon name={NAV_ICON[v]} size={18} /><span className="ui-row-text"><span className="ui-row-title">{MENU_LABEL[v] ?? LABEL[v]}</span></span><span className="ui-row-end"><Icon name="chevron-right" size={16} /></span></Link>)}</div></div>)}<SignOut className="btn btn-secondary sign-out" /></nav><div className="more-version"><VersionInfo /></div></section>
}
