// The launcher's draft in `sessionStorage` (frontend spec §7): what New
// Session keeps while it is open, and what another screen may put there
// for it ("Use <agent> instead" on a failed session, redesign 2026-12
// `SessionFailed`). New Session reads it when its `/new?host=&cwd=` names
// the same project, and owns it from then on.
import type { Picks } from './defaults'

export const LAUNCH_DRAFT = 'hennery.draft.__launcher__'

export interface LauncherDraft { host: string; cwd: string; agent: string; otherName: string; prompt: string; picks: Picks }

/** Put a draft there for New Session to open with: a first message in a
 *  project, for an agent. Storage that cannot hold it leaves New Session
 *  empty, which the link still opens. */
export function writeLauncherDraft(draft: Pick<LauncherDraft, 'host' | 'cwd' | 'agent' | 'prompt'>, owner: string): void {
  try { sessionStorage.setItem(LAUNCH_DRAFT, JSON.stringify({ owner, otherName: '', picks: {}, ...draft })) } catch { /* The link opens the launcher without the message. */ }
}
