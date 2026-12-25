// The Settings area (redesign 2026-12 §9): one left menu, grouped You,
// Agents, Hats (one entry per hat, and New hat), Connections, System, and
// the page beside it. A phone shows the menu as the More screen and each
// page alone.
import { useState, type ReactNode } from 'react'
import { Link, navigate } from '../router'
import { isAgentView, LABEL, MENU_LABEL, PATH, settingsGroups, type View } from '../lib/views'
import { hostsWith } from '../lib/agents'
import { Icon } from './ui'
import { McpBadge } from './McpScope'
import { NAV_ICON } from './NavigationRail'
import { useSessionScope } from './SessionScope'
import { safeColour } from '../lib/manage'
import { visible } from '../lib/text'
import NewHatDialog from '../screens/settings/NewHatDialog'
import { HatDot } from '../screens/settings/shared'

export function SettingsMenu({ views, current, hatId }: { views: readonly View[]; current: View | null; hatId?: string }) {
  const scope = useSessionScope()
  const [creating, setCreating] = useState(false)
  // "Off" beside an agent on for no host (redesign 2026-12 §9.1): only once
  // there is a host it could be on.
  const live = (scope?.hosts ?? []).filter(h => !h.revoked_at)
  return <nav className="settings-menu" aria-label="Settings">
    {settingsGroups(views).map(group => <div key={group.title} className="settings-menu-group">
      <p className="nav-section-label">{group.title}</p>
      {group.items.map(view => view === 'hats' ? <HatsMenu key="hats" hats={scope?.hats ?? null} current={current === 'hats' ? hatId : undefined} onNew={() => setCreating(true)} />
        : <Link key={view} to={PATH[view]} className={'nav-item' + (current === view ? ' on' : '')} aria-current={current === view ? 'page' : undefined}><Icon name={NAV_ICON[view]} size={18} /><span className="nav-label">{MENU_LABEL[view] ?? LABEL[view]}</span>{view === 'mcp' && <McpBadge />}{isAgentView(view) && live.length > 0 && hostsWith(live, view).length === 0 && <span className="ag-off" title={`${LABEL[view]} is on no host`}>Off</span>}</Link>)}
    </div>)}
    {creating && <NewHatDialog hosts={scope?.hosts ?? null} onCreated={hat => { setCreating(false); scope?.reloadHats(); navigate(`/settings/hats/${encodeURIComponent(hat.id)}`) }} onClose={() => setCreating(false)} />}
  </nav>
}

function HatsMenu({ hats, current, onNew }: { hats: { id: string; name: string; colour: string }[] | null; current?: string; onNew: () => void }) {
  return <>
    {(hats ?? []).map(hat => <Link key={hat.id} to={`/settings/hats/${encodeURIComponent(hat.id)}`} className={'nav-item' + (current === hat.id ? ' on' : '')} aria-current={current === hat.id ? 'page' : undefined}><HatDot colour={safeColour(hat.colour)} /><span className="nav-label">{visible(hat.name)}</span></Link>)}
    <button type="button" className="nav-item sp-new-hat" onClick={onNew}><Icon name="plus" size={14} /><span className="nav-label">New hat</span></button>
  </>
}

export default function SettingsFrame({ views, current, hatId, children }: { views: readonly View[]; current: View | null; hatId?: string; children: ReactNode }) {
  // A phone shows one page at a time, with the way back to the Settings list (More).
  return <div className="settings-split"><SettingsMenu views={views} current={current} hatId={hatId} /><div className="settings-content">
    {current !== 'settings' && <Link to="/more" className="settings-back" aria-label="Back to settings"><Icon name="arrow-left" size={18} /><span>Settings</span></Link>}
    {children}
  </div></div>
}
