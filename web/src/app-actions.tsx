import { createContext, useContext, useEffect, useState, useSyncExternalStore, type ReactNode } from 'react'
import type { SessionSummary } from './generated/view'
import type { HatItem, HostItem } from './generated/protocol'

const EMPTY_LOADED_SESSIONS: ReadonlyMap<string, SessionSummary> = new Map()
/** Read-only shared summaries for App-mounted consumers; no second controller. */
export function useLoadedSessions(): ReadonlyMap<string, SessionSummary> {
  return useActionSnapshot()?.context().loadedSessions ?? EMPTY_LOADED_SESSIONS
}

/** Stable R2 integration contract. Providers own mutations and capability checks;
 * the command host only discovers and dispatches enabled actions. */
export type SessionJumpActionId = 'previous-session' | `recent-session-${1 | 2 | 3 | 4 | 5}`
export type AppActionId = SessionJumpActionId | 'new-session' | 'rename-session' | 'add-host' | 'search-sessions' | 'toggle-rail' | 'toggle-details' | 'focus-composer' | 'open-work' | 'open-needs-you' | 'open-sessions' | 'open-hosts' | 'open-mcp' | 'open-hats' | 'open-claude' | 'open-codex' | 'open-grok' | 'open-settings' | 'open-browser' | 'open-skills' | 'open-apps' | 'open-limits' | 'open-worktrees' | 'open-collector' | 'open-usage' | 'open-commands'
export interface AppAction { label: string; enabled: boolean; run: () => void }
export interface AppContext { sessionId?: string; hostId?: string; cwd?: string; hatId?: string; scopeHatId?: string; recentSessions?: readonly SessionSummary[]; previousSessionId?: string; loadedSessions?: ReadonlyMap<string, SessionSummary>; hats?: readonly HatItem[]; hosts?: readonly HostItem[] }
export class AppActions {
  private entries = new Map<AppActionId, { token: symbol; action: AppAction; priority: number }[]>()
  private contexts: { token: symbol; context: AppContext; priority: number }[] = []
  private listeners = new Set<() => void>()
  private revision = 0
  subscribe = (fn: () => void) => { this.listeners.add(fn); return () => { this.listeners.delete(fn) } }
  snapshot = () => this.revision
  private changed() { this.revision++; this.listeners.forEach(fn => fn()) }
  register(id: AppActionId, action: AppAction, priority = 0) {
    const token = Symbol(id)
    this.entries.set(id, [...(this.entries.get(id) ?? []), { token, action, priority }]); this.changed()
    return () => {
      const entries = (this.entries.get(id) ?? []).filter(entry => entry.token !== token)
      if (entries.length) this.entries.set(id, entries); else this.entries.delete(id)
      this.changed()
    }
  }
  get(id: AppActionId) { return this.entries.get(id)?.reduce((chosen, entry) => entry.priority >= chosen.priority ? entry : chosen).action }
  available() { return [...this.entries.keys()].flatMap(id => { const action = this.get(id); return action?.enabled ? [{ id, ...action }] : [] }) }
  dispatch(id: AppActionId): boolean { const action = this.get(id); if (!action?.enabled) return false; action.run(); return true }
  registerContext(context: AppContext, priority = 0) {
    const token = Symbol('context'); this.contexts.push({ token, context, priority }); this.changed()
    return () => { this.contexts = this.contexts.filter(entry => entry.token !== token); this.changed() }
  }
  context(): AppContext { return Object.assign({}, ...[...this.contexts].sort((a, b) => a.priority - b.priority).map(entry => entry.context)) }
}
const Context = createContext<AppActions | null>(null)
export function AppActionsProvider({ children }: { children: ReactNode }) {
  const [actions] = useState(() => new AppActions())
  return <Context.Provider value={actions}>{children}</Context.Provider>
}
/** Nullable outside App so existing standalone screen tests remain usable. */
export function useAppActions() { return useContext(Context) }
export function useActionSnapshot() {
  const actions = useAppActions()
  useSyncExternalStore(actions?.subscribe ?? noSubscribe, actions?.snapshot ?? zero)
  return actions
}
const noSubscribe = () => () => {}
const zero = () => 0
export function useRegisterAction(id: AppActionId, action: AppAction, priority = 0) {
  const actions = useAppActions()
  useEffect(() => actions?.register(id, action, priority), [actions, id, action.enabled, action.label, action.run, priority])
}
export function useRegisterContext(context: AppContext, priority = 0) {
  const actions = useAppActions()
  useEffect(() => actions?.registerContext(context, priority), [actions, context.sessionId, context.hostId, context.cwd, context.hatId, context.scopeHatId, context.recentSessions, context.previousSessionId, context.loadedSessions, context.hats, context.hosts, priority])
}
