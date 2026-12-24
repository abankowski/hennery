// The launcher's draft in `sessionStorage` (frontend spec §7): what New
// Session keeps while it is open, and what another screen may put there
// for it ("Use <agent> instead" on a failed session, redesign 2026-12
// `SessionFailed`). New Session reads it when its `/new?host=&cwd=` names
// the same project, and owns it from then on.
import type { Picks } from './defaults'

export const LAUNCH_DRAFT = 'hennery.draft.__launcher__'

export interface LauncherDraft { host: string; cwd: string; agent: string; otherName: string; prompt: string; picks: Picks }

/** The draft New Session holds when it is one with a message in it: what
 *  another screen must not replace unasked. `owner` is who wrote it. */
export function heldLauncherDraft(): { owner: string; host: string; cwd: string; prompt: string } | null {
  try {
    const value = JSON.parse(sessionStorage.getItem(LAUNCH_DRAFT) ?? 'null') as unknown
    if (!value || typeof value !== 'object') return null
    const v = value as Record<string, unknown>
    if (typeof v.prompt !== 'string' || v.prompt.trim() === '' || typeof v.host !== 'string' || typeof v.cwd !== 'string') return null
    return { owner: typeof v.owner === 'string' ? v.owner : '', host: v.host, cwd: v.cwd, prompt: v.prompt }
  } catch { return null }
}

/** Put a draft there for New Session to open with: a first message in a
 *  project, for an agent. A draft with a message in it that someone else
 *  wrote (another screen, or New Session itself, for whatever project)
 *  stays unless `replace`, and one with no message never replaces one
 *  with a message: whether this one was written. Storage that cannot
 *  hold it leaves New Session empty, which the link still opens. */
export function writeLauncherDraft(draft: Pick<LauncherDraft, 'host' | 'cwd' | 'agent' | 'prompt'>, owner: string, replace = false): boolean {
  const held = heldLauncherDraft()
  if (held && !replace && (held.owner !== owner || draft.prompt.trim() === '')) return false
  try { sessionStorage.setItem(LAUNCH_DRAFT, JSON.stringify({ owner, otherName: '', picks: {}, ...draft })) } catch { /* The link opens the launcher without the message. */ }
  return true
}
