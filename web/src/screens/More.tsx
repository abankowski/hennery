// The phone's Settings menu (redesign 2026-12 §9, `SettingsPhone`): the
// same groups as the desktop menu, one row per page with one line of
// status and a chevron; the hats as rows of their own; New hat at the end
// of them.
import { useContext, useState } from 'react'
import { passkeys } from '../api/auth'
import { authDevices } from '../api/device'
import { hosts as listHosts } from '../api/manage'
import { useClient } from '../app-client'
import { LABEL, MENU_LABEL, PATH, settingsGroups, type View } from '../lib/views'
import { hostsWith } from '../lib/agents'
import { Link, navigate } from '../router'
import SignOut from '../components/SignOut'
import VersionInfo, { CollectorVersionContext } from '../components/VersionInfo'
import { Icon } from '../components/ui'
import { NAV_ICON } from '../components/NavigationRail'
import { useSessionScope } from '../components/SessionScope'
import { useResource } from '../hooks/useResource'
import { safeColour } from '../lib/manage'
import { visible } from '../lib/text'
import NewHatDialog from './settings/NewHatDialog'
import { HatDot } from './settings/shared'

interface Grant { revoked: boolean }
interface Workspace { state: string; users: number }
const plural = (n: number, one: string) => `${n} ${n === 1 ? one : one + 's'}`

/** One line under each page's name: counts where they are cheap to read, a
 *  fixed sentence otherwise. A read that fails leaves the line out. */
function useStatusLines(views: readonly View[]): Partial<Record<View, string>> {
  const client = useClient(), version = useContext(CollectorVersionContext)
  const quiet = <T,>(p: Promise<T>) => p.catch(() => null)
  const full = views.includes('hosts')
  const reads = useResource(async () => {
    const [keys, devices, hosts, grants, worktrees] = await Promise.all([
      quiet(passkeys(client)), quiet(authDevices(client)),
      full ? quiet(listHosts(client)) : null,
      views.includes('apps') ? quiet(client.request<Grant[]>('GET', '/api/external-clients')) : null,
      views.includes('worktrees') ? quiet(client.request<Workspace[]>('GET', '/api/workspaces')) : null,
    ])
    return { keys, devices, hosts, grants, worktrees }
  }, [client, full])
  const r = reads.data
  const lines: Partial<Record<View, string>> = {
    browser: 'Theme and notifications', claude: 'What a new Claude session starts with', codex: 'What a new Codex session starts with', grok: 'What a new Grok session starts with', mcp: 'Tools your agents can use',
    skills: 'Instructions and commands for hosts', limits: 'Idle and child sessions', usage: 'How much of each plan is used',
  }
  if (r?.keys && r.devices) lines.settings = `${plural(r.keys.length, 'passkey')}, ${plural(r.devices.length, 'device')}`
  if (r?.hosts) {
    const live = r.hosts.filter(h => !h.revoked_at); lines.hosts = `${live.filter(h => h.connected).length} of ${live.length} online`
    // An agent on no host says so (redesign 2026-12 §9.1).
    for (const agent of ['claude', 'codex', 'grok'] as const) {
      const on = hostsWith(live, agent).length
      if (on === 0) lines[agent] = 'Not on any host'
      else if (agent === 'grok') lines.grok = `On ${plural(on, 'host')}`
    }
  }
  if (r?.grants) { const n = r.grants.filter(g => !g.revoked).length; lines.apps = n ? `${n} can use your sessions` : 'None connected' }
  if (r?.worktrees) { const n = r.worktrees.filter(w => w.state === 'blocked' && w.users === 0).length; lines.worktrees = n ? `${n} need${n === 1 ? 's' : ''} a decision` : 'Nothing to do' }
  if (version?.collector_version) lines.collector = version.collector_version
  return lines
}

export default function More({ views }: { views: readonly View[] }) {
  const scope = useSessionScope(), lines = useStatusLines(views)
  const [creating, setCreating] = useState(false)
  return <section className="overview more-screen"><header className="overview-head"><h1>Settings</h1></header><nav className="more-nav" aria-label="More navigation">{settingsGroups(views).map(group => <div key={group.title} className="more-group"><h2>{group.title}</h2>{group.hint && <p>{group.hint}</p>}<div className="ui-group">{group.items.map(v => v === 'hats' ? <HatRows key="hats" hats={scope?.hats ?? null} onNew={() => setCreating(true)} /> : <Link key={v} to={PATH[v]} className="ui-row"><Icon name={NAV_ICON[v]} size={18} /><span className="ui-row-text"><span className="ui-row-title">{MENU_LABEL[v] ?? LABEL[v]}</span>{lines[v] && <span className="ui-row-desc">{lines[v]}</span>}</span><span className="ui-row-end"><Icon name="chevron-right" size={16} /></span></Link>)}</div></div>)}<SignOut className="btn btn-secondary sign-out" /></nav><div className="more-version"><VersionInfo /></div>
    {creating && <NewHatDialog hosts={scope?.hosts ?? null} onCreated={hat => { setCreating(false); scope?.reloadHats(); navigate(`/settings/hats/${encodeURIComponent(hat.id)}`) }} onClose={() => setCreating(false)} />}
  </section>
}

function HatRows({ hats, onNew }: { hats: { id: string; name: string; colour: string }[] | null; onNew: () => void }) {
  return <>
    {(hats ?? []).map(hat => <Link key={hat.id} to={`/settings/hats/${encodeURIComponent(hat.id)}`} className="ui-row"><HatDot colour={safeColour(hat.colour)} /><span className="ui-row-text"><span className="ui-row-title">{visible(hat.name)}</span></span><span className="ui-row-end"><Icon name="chevron-right" size={16} /></span></Link>)}
    <button type="button" className="ui-row sp-more-new" onClick={onNew}><Icon name="plus" size={18} /><span className="ui-row-text"><span className="ui-row-title">New hat</span></span></button>
  </>
}
