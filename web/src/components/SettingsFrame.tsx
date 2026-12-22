// The Settings area (redesign 2026-12 §9): one left menu, grouped You,
// Agents, Hats, Connections, System, and the page beside it. A phone shows
// the menu as the More screen and each page alone.
import type { ReactNode } from 'react'
import { Link } from '../router'
import { LABEL, MENU_LABEL, PATH, settingsGroups, type View } from '../lib/views'
import { Icon } from './ui'
import { McpBadge } from './McpScope'
import { NAV_ICON } from './NavigationRail'

export function SettingsMenu({ views, current }: { views: readonly View[]; current: View | null }) {
  return <nav className="settings-menu" aria-label="Settings">
    {settingsGroups(views).map(group => <div key={group.title} className="settings-menu-group">
      <p className="nav-section-label">{group.title}</p>
      {group.items.map(view => <Link key={view} to={PATH[view]} className={'nav-item' + (current === view ? ' on' : '')} aria-current={current === view ? 'page' : undefined}><Icon name={NAV_ICON[view]} size={18} /><span className="nav-label">{MENU_LABEL[view] ?? LABEL[view]}</span>{view === 'mcp' && <McpBadge />}</Link>)}
    </div>)}
  </nav>
}

export default function SettingsFrame({ views, current, children }: { views: readonly View[]; current: View | null; children: ReactNode }) {
  // A phone shows one page at a time, with the way back to the Settings list (More).
  return <div className="settings-split"><SettingsMenu views={views} current={current} /><div className="settings-content">
    {current !== 'settings' && <Link to="/more" className="settings-back" aria-label="Back to settings"><Icon name="arrow-left" size={18} /><span>Settings</span></Link>}
    {children}
  </div></div>
}
