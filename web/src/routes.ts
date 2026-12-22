export type RouteName =
  | 'setup'
  | 'login'
  | 'external_mcp_consent'
  | 'sessions'
  | 'work'
  | 'needs-you'
  | 'more'
  | 'agents'
  | 'session'
  | 'new'
  | 'hosts'
  | 'mcp'
  | 'skills'
  | 'hats'
  | 'apps'
  | 'settings'
  | 'browser'
  | 'limits'
  | 'worktrees'
  | 'collector'
  | 'usage'
  | 'not_found'

export interface Route {
  name: RouteName
  /** `/sessions/:id`'s id, decoded; a hat's on `/settings/hats/:id`, an
   *  MCP server's on `/settings/mcp/:id`, a skill's on `/settings/skills/:id`,
   *  an agent's name on `/settings/agents/:agent`. */
  id?: string
  /** `/settings/hats/:id/edit`: the hat's name, colour and folders. */
  edit?: boolean
}

const STATIC: Record<string, RouteName> = {
  '/setup': 'setup',
  '/login': 'login',
  '/external-mcp/consent': 'external_mcp_consent',
  '/sessions': 'sessions',
  '/work': 'work',
  '/needs-you': 'needs-you',
  '/more': 'more',
  '/new': 'new',
  '/settings': 'settings',
  '/settings/hosts': 'hosts',
  '/settings/mcp': 'mcp',
  '/settings/skills': 'skills',
  '/settings/hats': 'hats',
  '/settings/apps': 'apps',
  '/settings/browser': 'browser',
  '/settings/limits': 'limits',
  '/settings/worktrees': 'worktrees',
  '/settings/collector': 'collector',
  '/settings/usage': 'usage',
}

/** The addresses the configuration pages had before they moved under
 *  Settings (redesign 2026-12 §9): still understood, and replaced by the new
 *  one on arrival (`movedTo`). */
export const MOVED: Record<string, string> = {
  '/defaults': '/settings/agents/claude',
  '/settings/defaults': '/settings/agents/claude',
  '/hosts': '/settings/hosts',
  '/mcp': '/settings/mcp',
  '/skills': '/settings/skills',
  '/hats': '/settings/hats',
  '/external-mcp': '/settings/apps',
}

/** The route `pathname` names. A trailing slash is the same route. */
export function match(pathname: string): Route {
  const path = pathname.length > 1 ? pathname.replace(/\/+$/, '') : pathname
  if (path === '/') return { name: 'sessions' }
  const name = STATIC[path]
  if (name) return { name }
  if (MOVED[path]) return match(MOVED[path])
  const session = /^\/sessions\/([^/]+)$/.exec(path)
  if (session) {
    try {
      return { name: 'session', id: decodeURIComponent(session[1]) }
    } catch {
      return { name: 'not_found' }
    }
  }
  const one = /^\/settings\/(mcp|skills|agents)\/([^/]+)$/.exec(path)
  if (one) {
    try {
      return { name: one[1] as RouteName, id: decodeURIComponent(one[2]) }
    } catch {
      return { name: 'not_found' }
    }
  }
  const hat = /^\/settings\/hats\/([^/]+)(\/edit)?$/.exec(path)
  if (hat) {
    try {
      return { name: 'hats', id: decodeURIComponent(hat[1]), edit: hat[2] !== undefined }
    } catch {
      return { name: 'not_found' }
    }
  }
  return { name: 'not_found' }
}

/** Where an old configuration address now lives, or `null` for any other.
 *  The old Defaults page named its agent and hat in the query: they go into
 *  the agent page's address (`?agent=codex&hat=x` is `/codex?hat=x`). */
export function movedTo(pathname: string, search = ''): string | null {
  const path = pathname.length > 1 ? pathname.replace(/\/+$/, '') : pathname
  const to = MOVED[path]
  if (!to) return null
  if (path !== '/defaults' && path !== '/settings/defaults') return to + search
  const query = new URLSearchParams(search), agent = query.get('agent') || 'claude'
  const kept = new URLSearchParams()
  for (const key of ['hat', 'return']) if (query.get(key)) kept.set(key, query.get(key)!)
  return `/settings/agents/${encodeURIComponent(agent)}${kept.size ? `?${kept}` : ''}`
}

/** App documents only; API, auth and MCP proxy documents never get replaced. */
export function updateRoute(pathname: string): boolean {
  if (pathname === '/api' || pathname.startsWith('/api/') || pathname.startsWith('/mcp/')) return false
  return !['setup', 'login', 'external_mcp_consent', 'not_found'].includes(match(pathname).name)
}
