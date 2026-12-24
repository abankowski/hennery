import type { DeploymentMode } from '../generated/protocol'
import type { RouteName } from '../router'
export type View = 'work' | 'needs-you' | 'sessions' | 'new' | 'hosts' | 'mcp' | 'skills' | 'hats' | 'claude' | 'codex' | 'grok' | 'apps' | 'settings' | 'browser' | 'limits' | 'worktrees' | 'collector' | 'usage' | 'more'
const BY_MODE: Record<DeploymentMode, readonly View[]> = {
  full: ['work', 'needs-you', 'sessions', 'new', 'claude', 'codex', 'grok', 'hosts', 'mcp', 'skills', 'hats', 'apps', 'settings', 'browser', 'limits', 'worktrees', 'collector', 'usage', 'more'],
  gateway: ['mcp', 'settings', 'browser', 'collector', 'more'],
}
export function viewsOf(mode: DeploymentMode): readonly View[] { return BY_MODE[mode] }
/** The agents with a menu entry of their own, in the menu's order
 *  (redesign 2026-12 §9.1: Grok after Codex, always). */
export const AGENT_VIEWS = ['claude', 'codex', 'grok'] as const
export type AgentView = (typeof AGENT_VIEWS)[number]
export function isAgentView(view: View | null): view is AgentView { return view !== null && (AGENT_VIEWS as readonly string[]).includes(view) }
/** An agent's page is the Claude, Codex or Grok entry; another agent's
 *  belongs to no menu entry. */
export function viewOf(route: RouteName, id?: string): View | null {
  if (route === 'session') return 'sessions'
  if (route === 'agents') return (AGENT_VIEWS as readonly string[]).includes(id ?? '') ? (id as AgentView) : null
  return route === 'setup' || route === 'login' || route === 'external_mcp_consent' || route === 'not_found' ? null : route
}
export const LABEL: Record<View, string> = { work: 'Work', 'needs-you': 'Needs you', sessions: 'Sessions', new: 'New session', claude: 'Claude', codex: 'Codex', grok: 'Grok', hosts: 'Hosts', mcp: 'MCP servers', skills: 'Skills and hooks', hats: 'Hats', apps: 'Connected apps', settings: 'Settings', browser: 'This browser', limits: 'Session limits', worktrees: 'Worktrees', collector: 'Collector', usage: 'Usage', more: 'More' }
export const PATH: Record<View, string> = { work: '/work', 'needs-you': '/needs-you', sessions: '/sessions', new: '/new', claude: '/settings/agents/claude', codex: '/settings/agents/codex', grok: '/settings/agents/grok', hosts: '/settings/hosts', mcp: '/settings/mcp', skills: '/settings/skills', hats: '/settings/hats', apps: '/settings/apps', settings: '/settings', browser: '/settings/browser', limits: '/settings/limits', worktrees: '/settings/worktrees', collector: '/settings/collector', usage: '/settings/usage', more: '/more' }
/** The rail's own items, in order; everything else lives under Settings. */
export const RAIL_VIEWS: readonly View[] = ['needs-you', 'work', 'sessions', 'new', 'settings']
/** The rail's destinations: the five of the design, or, with no sessions to show (the gateway), what the deployment configures. */
/** The rail's destinations: the cockpit's own, or in gateway mode MCP and
 *  Settings (its other pages live under Settings). */
export function railViews(views: readonly View[]): View[] { return views.includes('sessions') ? RAIL_VIEWS.filter(view => views.includes(view)) : views.filter(view => view !== 'more' && (view === 'settings' || view === 'mcp' || !isSettingsView(view))) }
/** The views that are pages of the Settings area (redesign 2026-12 §9). */
export const SETTINGS_VIEWS: readonly View[] = ['settings', 'browser', 'claude', 'codex', 'grok', 'hats', 'hosts', 'mcp', 'skills', 'apps', 'limits', 'worktrees', 'collector', 'usage']
export function isSettingsView(view: View | null): boolean { return view !== null && SETTINGS_VIEWS.includes(view) }
export interface SettingsGroup { title: string; hint?: string; items: View[] }
/** The Settings menu: You, Agents, Hats, Connections, System. Only the pages
 *  this deployment offers. */
export function settingsGroups(views: readonly View[]): SettingsGroup[] {
  const groups: SettingsGroup[] = [
    { title: 'You', items: ['settings', 'browser'] },
    { title: 'Agents', hint: 'What new sessions start with, and how much of each plan is used.', items: ['claude', 'codex', 'grok', 'usage'] },
    { title: 'Hats', hint: 'What is different in each hat.', items: ['hats'] },
    { title: 'Connections', hint: 'What Hennery works with.', items: ['hosts', 'mcp', 'skills', 'apps'] },
    { title: 'System', items: ['limits', 'worktrees', 'collector'] },
  ]
  return groups.map(group => ({ ...group, items: group.items.filter(view => views.includes(view)) })).filter(group => group.items.length > 0)
}
/** The label a Settings page has in the menu: the Account page is "Account"
 *  there, "Settings" everywhere else. */
export const MENU_LABEL: Partial<Record<View, string>> = { settings: 'Account' }
export function tabsOf(mode: DeploymentMode, work = false): View[] { return mode === 'full' ? ['needs-you', 'sessions', 'new', work ? 'work' : 'hosts', 'more'] : ['mcp', 'more'] }
