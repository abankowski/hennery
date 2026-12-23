import { Link } from '../router'
import type { DeploymentMode } from '../generated/protocol'
import { isSettingsView, LABEL, PATH, tabsOf, type View } from '../lib/views'
import { Icon } from './ui'
import { NAV_ICON } from './NavigationRail'
import { WaitingBadge } from './SessionScope'
export default function BottomNavigation({ mode, current, work }: { mode: DeploymentMode; current: View | null; work?: boolean }) {
  // Settings pages sit under More on a phone.
  const on = (v: View) => v === current || (v === 'more' && current !== null && isSettingsView(current) && !tabsOf(mode, work).includes(current))
  return <nav className="tabbar" aria-label="Primary navigation">{tabsOf(mode, work).map(v => <Link key={v} to={PATH[v]} className={'tab' + (on(v) ? ' on' : '')} aria-label={v === 'new' ? 'New' : LABEL[v]} aria-current={on(v) ? 'page' : undefined}><Icon name={NAV_ICON[v]} size={20} /><span>{v === 'new' ? 'New' : LABEL[v]}</span>{v === 'needs-you' && <WaitingBadge />}</Link>)}</nav>
}
