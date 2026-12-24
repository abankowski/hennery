import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react'
import { capabilities } from '../api/auth'
import { messageOf } from '../api/errors'
import { useClient } from '../app-client'
import { useRegisterAction, useRegisterContext, type AppActionId } from '../app-actions'
import type { CapabilitiesResponse } from '../generated/protocol'
import { isAgentView, isSettingsView, LABEL, PATH, viewOf, viewsOf, type View } from '../lib/views'
import { Link, navigate, useLocation, type Route } from '../router'
import { movedTo } from '../routes'
import Hats from '../screens/Hats'
import Hosts from '../screens/Hosts'
import Mcp from '../screens/Mcp'
import Placeholder from '../screens/Placeholder'
import CollectorDown from '../screens/CollectorDown'
import NotFound from '../screens/NotFound'
import Skills from '../screens/Skills'
import Sessions from '../screens/Sessions'
import NeedsYou from '../screens/NeedsYou'
import More from '../screens/More'
import PushForeground from './PushForeground'
import SessionView from '../screens/Session'
import SessionScope, { useSessionScope, WaitingBadge } from './SessionScope'
import McpScope, { McpBadge } from './McpScope'
import NavigationRail from './NavigationRail'
import SettingsFrame from './SettingsFrame'
import BottomNavigation from './BottomNavigation'
import Toasts from './Toasts'
import { CollectorVersionContext } from './VersionInfo'
import { usePersistentToggle } from '../hooks/usePersistentToggle'
import { agentLabel } from '../lib/agent'
import '../styles/shell.css'
const Work = lazy(() => import('../screens/work/Work'))
const Settings = lazy(() => import('../screens/Settings'))
const Browser = lazy(() => import('../screens/settings/Browser'))
const Limits = lazy(() => import('../screens/settings/Limits'))
const Worktrees = lazy(() => import('../screens/settings/Worktrees'))
const Collector = lazy(() => import('../screens/settings/Collector'))
const UsagePage = lazy(() => import('../screens/settings/Usage'))
const AgentPage = lazy(() => import('../screens/settings/Agent'))
const NewSessionFrame = lazy(() => import('./NewSessionFrame'))
const NewSession = lazy(() => import('../screens/NewSession'))
const ExternalMcp = lazy(() => import('../screens/ExternalMcp'))
export const DESKTOP = '(min-width: 768px)'
export const COLLECTOR_REFRESH_MS = 150
function SessionRoute({ id, work }: { id: string; work: boolean }) {
  const list = useSessionScope()?.list
  return <SessionView id={id} work={work} summary={list?.all.get(id)} awaitSummary={!!list && list.loading && !list.error} onRemoved={list?.remove} />
}
function NavigationAction({ view, enabled }: { view: View; enabled: boolean }) {
  const id = view === 'new' ? 'new-session' : `open-${view}` as AppActionId
  const run = useCallback(() => navigate(PATH[view]), [view])
  useRegisterAction(id, { label: LABEL[view], enabled, run }, -1)
  return null
}
function Frame({ caps, route }: { caps: CapabilitiesResponse; route: Route }) {
  const [collapsed, setCollapsed] = usePersistentToggle('hennery.railCollapsed', false)
  const { pathname, search } = useLocation()
  // The configuration pages moved under Settings: an old address is replaced by the new one.
  const moved = movedTo(pathname, search)
  useEffect(() => { if (moved) navigate(moved, { replace: true }) }, [moved])
  const views = viewsOf(caps.mode)
  const advertised = views.filter(view => (view !== 'work' || caps.features.includes('native_work')) && ((view !== 'claude' && view !== 'codex') || caps.features.includes('session_defaults')) && (view !== 'skills' || caps.features.includes('skills')))
  const current = viewOf(route.name, route.id)
  const shown = (current !== null && views.includes(current)) || (route.name === 'agents' && views.includes('claude'))
  const scope = useSessionScope()
  useRegisterContext({ hatId: scope?.hat || undefined }, -1)
  useRegisterAction('toggle-rail', { label: 'Toggle navigation', enabled: true, run: () => setCollapsed(!collapsed) }, -1)
  useRegisterAction('add-host', { label: 'Add host', enabled: views.includes('hosts'), run: () => navigate('/settings/hosts?add=1') })
  useRegisterAction('search-sessions', { label: 'Search sessions', enabled: caps.mode === 'full', run: () => {
    navigate('/sessions?search=1')
    // A request on another route focuses only after the overview has mounted.
    requestAnimationFrame(() => document.querySelector<HTMLInputElement>('[aria-label="Search sessions"]')?.focus())
  } }, -1)
  const settingsPage = shown && (isSettingsView(current) || route.name === 'agents')
  const page = route.name === 'not_found' ? <NotFound sessions={views.includes('sessions')} />
      : !shown ? <Placeholder title={current ? LABEL[current] : 'hennery'} text="This view is not part of this deployment." />
      : route.name === 'work' ? caps.features.includes('native_work') ? <Work /> : <Placeholder title="Work" text="This view is not part of this deployment." />
      : route.name === 'sessions' ? <Sessions />
      : route.name === 'needs-you' ? <NeedsYou />
      : route.name === 'more' ? <More views={advertised} />
      : route.name === 'agents' ? caps.features.includes('session_defaults') ? <AgentPage key={route.id} agent={route.id ?? ''} /> : <Placeholder title={agentLabel(route.id)} text="Agent settings are not part of this deployment." />
      : route.name === 'hosts' ? <Hosts />
      : route.name === 'hats' ? <Hats id={route.id} edit={route.edit === true} push={caps.features.includes('web_push')} />
      : route.name === 'browser' ? <Browser push={caps.features.includes('web_push')} />
      : route.name === 'limits' ? <Limits />
      : route.name === 'usage' ? <UsagePage />
      : route.name === 'worktrees' ? <Worktrees />
      : route.name === 'collector' ? <Collector push={caps.features.includes('web_push')} sessions={caps.mode === 'full'} />
      : route.name === 'apps' ? <ExternalMcp />
      : route.name === 'settings' ? <Settings push={caps.features.includes('web_push')} sessions={caps.mode === 'full'} />
      : route.name === 'new' ? <NewSessionFrame><NewSession /></NewSessionFrame>
      : route.name === 'mcp' ? caps.features.includes('mcp_connections') ? <Mcp stdio={caps.features.includes('mcp_stdio')} oauth={caps.features.includes('mcp_oauth')} id={route.id} /> : <Placeholder title="MCP" text="The MCP gateway is not part of this deployment." />
      : route.name === 'skills' ? caps.features.includes('skills') ? <Skills hookSets={caps.features.includes('hook_sets')} id={route.id} /> : <Placeholder title="Skills" text="Skills are not part of this deployment." />
      : route.name === 'session' ? <SessionRoute key={route.id} id={route.id ?? ''} work={caps.features.includes('native_work')} /> : null
  return <div className={'app' + (collapsed ? ' app-collapsed' : '') + (route.name === 'session' ? ' app-session' : '')}>
    {(['needs-you', 'sessions', 'work', 'new', 'hosts', 'mcp', 'skills', 'hats', 'claude', 'codex', 'grok', 'settings', 'browser', 'apps', 'limits', 'worktrees', 'collector', 'usage'] as const).map(view => <NavigationAction key={view} view={view} enabled={advertised.includes(view) && (view !== 'mcp' || caps.features.includes('mcp_connections')) && (view !== 'skills' || caps.features.includes('skills')) && (!isAgentView(view) || caps.features.includes('session_defaults'))} />)}
    {caps.features.includes('web_push') && <PushForeground />}
    <NavigationRail views={advertised} current={current} collapsed={collapsed} toggle={() => setCollapsed(!collapsed)} />
    <div className="shell">{!['sessions', 'needs-you', 'session', 'more','work'].includes(route.name) && <header className="mtopbar"><span className="mtb-title">{route.name === 'agents' ? agentLabel(route.id) : current ? LABEL[current] : 'hennery'}</span><McpBadge link /></header>}{route.name === 'session' && (scope?.list.counts.waiting ?? 0) > 0 && <div className="session-scope-status"><Link to="/needs-you">Needs you <WaitingBadge /></Link></div>}<main className="main">
      <Suspense fallback={<p role="status">Loading…</p>}>
      {settingsPage ? <SettingsFrame views={advertised} current={current} hatId={route.name === 'hats' ? route.id : undefined}>{page}</SettingsFrame> : page}
      </Suspense>
    </main><Toasts /><BottomNavigation mode={caps.mode} current={current} work={advertised.includes('work')} /></div>
  </div>
}
export default function Shell({ route }: { route: Route }) {
  const client = useClient()
  const [caps, setCaps] = useState<CapabilitiesResponse | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [attempt, setAttempt] = useState(0)
  const refreshTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const retry = useCallback(() => setAttempt(n => n + 1), [])
  const refresh = useCallback(() => {
    clearTimeout(refreshTimer.current)
    refreshTimer.current = setTimeout(() => { refreshTimer.current = undefined; setAttempt(n => n + 1) }, COLLECTOR_REFRESH_MS)
  }, [])
  useEffect(() => {
    let live = true; setError(null)
    capabilities(client).then(c => { if (live) setCaps(c) }, err => { if (live && !(err instanceof Error && err.name === 'Unauthenticated')) setError(messageOf(err)) })
    return () => { live = false }
  }, [client, attempt])
  useEffect(() => { if (caps?.mode === 'gateway' && route.name === 'sessions') navigate('/settings/mcp', { replace: true }) }, [caps?.mode, route.name])
  useEffect(() => {
    const visible = () => { if (document.visibilityState === 'visible') refresh() }
    window.addEventListener('online', refresh)
    window.addEventListener('focus', refresh)
    document.addEventListener('visibilitychange', visible)
    return () => {
      window.removeEventListener('online', refresh)
      window.removeEventListener('focus', refresh)
      document.removeEventListener('visibilitychange', visible)
      clearTimeout(refreshTimer.current)
    }
  }, [refresh])
  if (!caps) return error ? <CollectorDown key={attempt} error={error} onRetry={retry} /> : <div className="auth"><p className="auth-loading" role="status">Loading…</p></div>
  const frame = <CollectorVersionContext.Provider value={caps}><Frame caps={caps} route={route} /></CollectorVersionContext.Provider>
  const scoped = caps.mode === 'full' ? <SessionScope route={route} onReconnect={refresh}>{frame}</SessionScope> : frame
  return caps.features.includes('mcp_connections') && caps.features.includes('mcp_oauth') ? <McpScope active={route.name === 'mcp'}>{scoped}</McpScope> : scoped
}
