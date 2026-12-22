import { useEffect, useRef, useState } from 'react'
import { ApiFailure } from '../api/errors'
import { useClient } from '../app-client'
import type { NewLikeThisResponse, WorkspacePreparationFailure } from '../generated/protocol'
import { saveDraft } from '../lib/drafts'
import { confirmStart, rememberConfigurationReview, sessionHref, startRefusal } from '../lib/start'
import { navigate } from '../router'
import { subscribeNavigation } from '../router-events'
import { preparationFailure, type WorkspaceOptions } from '../components/WhereItWorks'

// Like launcher drafts, sign-out clears this operation's browser lifetime.
const LOGIN = 'hennery.draft.__new_like_this_login__'

// A list owner may survive its source row; that must not revive navigation.
export function useNewLikeThis(id: string, sourceIsCurrent?: () => boolean) {
  const client = useClient()
  const live = useRef(false), pending = useRef(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  /** A worktree whose preparation failed: kept, with what to do with it. */
  const [kept, setKept] = useState<WorkspacePreparationFailure | null>(null)
  useEffect(() => { live.current = true; return () => { live.current = false } }, [id])

  async function start(workspace?: WorkspaceOptions | { existing: string } | null, prompt = '') {
    if (pending.current) return
    pending.current = true
    setBusy(true); setError(null)
    let token: string | null = null
    try {
      token = sessionStorage.getItem(LOGIN) ?? crypto.randomUUID()
      sessionStorage.setItem(LOGIN, token)
    } catch { token = null /* The mounted view still has its navigation lifetime. */ }
    const path = location.pathname + location.search
    let navigated = false
    const unsubscribe = subscribeNavigation(() => { navigated = true })
    const current = () => {
      if (!live.current || sourceIsCurrent?.() === false || navigated || path !== location.pathname + location.search) return false
      if (token === null) return true
      try { return sessionStorage.getItem(LOGIN) === token } catch { return false }
    }
    // Signing out ends the browser lifetime of what this start keeps.
    const signedOut = () => {
      if (token === null) return false
      try { return sessionStorage.getItem(LOGIN) !== token } catch { return true }
    }
    // An undelivered first message is the new session's draft whether or not
    // this view may still navigate to it: a closed dialog loses nothing.
    const keep = (session: string) => { if (prompt.trim() !== '' && !signedOut()) saveDraft(session, prompt) }
    const open = (href: string) => navigate(`${href}${href.includes('?') ? '&' : '?'}focus=prompt`)
    try {
      const created = await client.request<NewLikeThisResponse>('POST', `/api/sessions/${encodeURIComponent(id)}/new-like-this`, workspace ?? undefined)
      // The session exists now: a dialog closed meanwhile neither confirms
      // nor sends, but the message waits in it.
      if (!current()) { keep(created.session_id); return }
      let actual: import('../generated/protocol').SessionCatalog | null = null
      const confirmed = await confirmStart(client, created.session_id, created.hat_id, created.config, 30_000, true, catalog => { actual = catalog })
      if (confirmed !== 'confirmed') {
        if (!signedOut()) rememberConfigurationReview(created.session_id, null, created.config, actual)
        keep(created.session_id)
        if (!current()) return
        open(sessionHref(created.session_id, { kind: 'settings_unconfirmed' }))
        return
      }
      // A dialog closed before the start was confirmed sends nothing: the
      // message waits in the session instead.
      if (!current()) { keep(created.session_id); return }
      if (prompt.trim() !== '') {
        // The first message goes after the start is confirmed, like the launcher's.
        try {
          await client.request('POST', `/api/sessions/${encodeURIComponent(created.session_id)}/prompt`, { content: [{ type: 'text', text: prompt }] })
        } catch (err) {
          keep(created.session_id)
          if (!current()) return
          open(sessionHref(created.session_id, { kind: 'prompt_failed', code: err instanceof ApiFailure ? err.code : 'unknown' }))
          return
        }
      }
      if (!current()) return
      open(sessionHref(created.session_id))
    } catch (err) {
      // The session exists and its start may have landed: the message is
      // its draft, as the launcher keeps it.
      const known = err instanceof ApiFailure && err.sessionId ? err.sessionId : null
      if (known) keep(known)
      if (!current()) return
      const failure = preparationFailure(err)
      if (failure) { setKept(failure); return }
      if (known && err instanceof ApiFailure) {
        const kept = prompt.trim() !== ''
        open(sessionHref(known, err.code === 'delivery_unknown' ? { kind: 'start_unknown', kept } : { kind: 'settings_unconfirmed' }))
      } else {
        const words: Record<string, string> = {
          hat_mismatch: 'This project now belongs to a different hat. Review its path rules before creating a session like this one.',
          configuration_unavailable: 'This session has no reported settings to copy. Start a new session and choose its settings.',
          not_found: 'This session is no longer available. Refresh the list.',
        }
        setError(err instanceof ApiFailure && Object.hasOwn(words, err.code) ? words[err.code] : startRefusal(err))
      }
    } finally {
      unsubscribe()
      pending.current = false
      if (live.current) setBusy(false)
    }
  }
  return { start, busy, error, kept, setKept, setError }
}
