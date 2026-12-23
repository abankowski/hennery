// A save or confirmation that runs on with no answer: after `BUSY_LIMIT_MS`
// its dialog says that the outcome is unknown and lets itself be closed.
// What answers late is ignored by its owner (a `live` ref, or the dialog is
// gone).
import { useEffect, useState } from 'react'

export const BUSY_LIMIT_MS = 30_000
export const OVERDUE = 'No answer yet. The outcome is unknown: it may have gone through. You can close this and check.'

/** `true` once `busy` has held for `limitMs`; `false` again when it ends. */
export function useOverdue(busy: boolean, limitMs = BUSY_LIMIT_MS): boolean {
  const [overdue, setOverdue] = useState(false)
  useEffect(() => {
    if (!busy) { setOverdue(false); return }
    const timer = setTimeout(() => setOverdue(true), limitMs)
    return () => clearTimeout(timer)
  }, [busy, limitMs])
  return busy && overdue
}
