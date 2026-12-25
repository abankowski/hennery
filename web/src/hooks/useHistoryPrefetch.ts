// Older pages read in the background once the first is shown (redesign
// 2026-12 §5.1): the session opens with the newest `ENTRY_PAGE` entries as
// before, and `PREFETCH_PAGES` more pages of them come by themselves, one
// request at a time, each when the browser is idle (`requestIdleCallback`,
// with its own limit so a busy page still gets them; a timeout where the
// browser has none), and only while the tab is shown: a hidden tab goes
// on when it is shown again. The store's `prefetchOlder` reads each: no
// spinner, nothing said, and a page that fails ends the run quietly.
//
// The run is per first page (`loads`): a resync, which replaces the items,
// starts one more, never a loop (a page that fails ends it, and the store
// bounds the resyncs). `ready` says when a page may be asked for (by
// entries, loaded, something older, no error standing, the hat's limit not
// reached); `cancel` ends the run for good (a jump loads its own pages).
import { useEffect, useState } from 'react'

/** Older pages read in the background after the first. */
export const PREFETCH_PAGES = 2
/** How long the idle callback may wait before it runs anyway. */
const IDLE_TIMEOUT_MS = 1000
/** The wait where there is no `requestIdleCallback` (Safari). */
const FALLBACK_MS = 200

export interface HistoryPrefetch {
  /** A page may be asked for now. */
  ready: boolean
  /** The run ends for good (a jump is loading what it needs). */
  cancel: boolean
  /** First pages taken (`SessionItems.loads`): a new one is a new run. */
  loads: number
  /** Pages per run; `PREFETCH_PAGES` by default. */
  pages?: number
  /** Each page's size; the store's default with none. */
  entries?: number
  /** The store's `prefetchOlder`: whether a page was prepended. */
  load: (entries?: number) => Promise<boolean>
}

/** `go` once the browser is idle; answers how to call it off. */
function whenIdle(go: () => void): () => void {
  if (typeof requestIdleCallback === 'function') {
    const handle = requestIdleCallback(go, { timeout: IDLE_TIMEOUT_MS })
    return () => cancelIdleCallback(handle)
  }
  const timer = setTimeout(go, FALLBACK_MS)
  return () => clearTimeout(timer)
}

/** `go` once the tab is shown and the browser idle (shown still when the
 *  idle moment comes: a tab hidden meanwhile waits to be shown again);
 *  answers how to call it off. */
function whenShownAndIdle(go: () => void): () => void {
  let undo: () => void = () => {}
  const check = () => {
    if (document.visibilityState === 'hidden') {
      document.addEventListener('visibilitychange', check, { once: true })
      undo = () => document.removeEventListener('visibilitychange', check)
    } else undo = whenIdle(() => (document.visibilityState === 'hidden' ? check() : go()))
  }
  check()
  return () => undo()
}

/** Pages taken in this run so far (`done`), for tests and the head. */
export function useHistoryPrefetch({ ready, cancel, loads, pages = PREFETCH_PAGES, entries, load }: HistoryPrefetch): { done: number } {
  const [state, setState] = useState<{ loads: number; done: number }>({ loads, done: 0 })
  const done = state.loads === loads ? state.done : 0
  useEffect(() => {
    if (cancel && done < pages) setState({ loads, done: pages })
  }, [cancel, done, pages, loads])
  useEffect(() => {
    if (!ready || cancel || done >= pages) return
    let live = true
    const undo = whenShownAndIdle(() => {
      if (!live) return
      // The page counts whenever it comes (the effect may have been
      // replaced meanwhile, by a size that changed), for the run it was
      // asked in; one of an earlier run that comes late counts for nothing.
      void load(entries).then(got => setState(prev => {
        if (prev.loads > loads) return prev
        const before = prev.loads === loads ? prev.done : 0
        return { loads, done: got ? before + 1 : pages }
      }))
    })
    return () => { live = false; undo() }
  }, [ready, cancel, done, pages, loads, entries, load])
  return { done }
}
