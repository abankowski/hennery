import { useModalLayer } from './ui/useModalLayer'
// A confirmation before an action that cannot be taken back (frontend spec
// §8: renaming or revoking a host, purging a hat, removing a passkey or a
// device). The action runs from here: while it runs the dialog stays open,
// so a step-up dialog can open over it, and a refusal is shown in it, as
// text. Focus moves in, stays in (Tab cycles within it, and a click on the
// backdrop keeps it), and goes back where it was when it closes, or to
// `returnFocus` when that is gone.
import { useEffect, useId, useRef, useState, type ReactNode } from 'react'
import { messageOf } from '../api/errors'
import { Text } from '../lib/text'
import { OVERDUE, useOverdue } from './ui/useOverdue'

interface Props {
  title: string
  children: ReactNode
  /** The button that runs `action`. */
  confirm: string
  danger?: boolean
  warning?: boolean
  /** The action cannot run now; the body says why. */
  disabled?: boolean
  /** Runs on the confirm button; the dialog closes when it resolves. */
  action: () => Promise<void>
  onClose: () => void
  /** Where focus goes on close when what opened the dialog is gone (the
   *  action removed it, or it was gone before the dialog opened). Read on
   *  close. */
  returnFocus?: () => HTMLElement | null
}

export default function ConfirmDialog({ title, children, confirm, danger, warning, disabled, action, onClose, returnFocus }: Props) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const dialog = useRef<HTMLDivElement>(null)
  const { trap, holdFocus } = useModalLayer(dialog)
  const live = useRef(true)
  const titleId = useId()
  const fallback = useRef(returnFocus)
  fallback.current = returnFocus
  // An action that runs on with no answer: after a while the outcome is
  // unknown, the dialog says so and can be closed; the late answer is ignored.
  const overdue = useOverdue(busy)
  const closable = !busy || overdue
  /** Which run is current; a run abandoned by a close answers to nobody. */
  const attempt = useRef(0)
  const close = () => {
    if (busy) { attempt.current++; setBusy(false) }
    onClose()
  }

  useEffect(() => {
    live.current = true
    const before = document.activeElement as HTMLElement | null
    dialog.current?.querySelector<HTMLElement>('[data-autofocus]')?.focus()
    return () => {
      live.current = false
      // An opener removed as the dialog opened leaves focus on the body.
      const gone = !before || before === document.body || !before.isConnected
      const back = gone ? fallback.current?.() : before
      back?.focus?.()
    }
  }, [])

  const run = async () => {
    // Its buttons are disabled while the action runs: focus is held by the
    // dialog itself, so a step-up opened over it returns focus here.
    dialog.current?.focus()
    const mine = ++attempt.current
    const current = () => live.current && mine === attempt.current
    setBusy(true)
    setError(null)
    try {
      await action()
      if (current()) onClose()
    } catch (err) {
      if (current()) setError(messageOf(err))
    } finally {
      if (current()) setBusy(false)
    }
  }

  return (
    <div className="overlay" onKeyDown={(e) => trap(e, close, closable)} onMouseDown={holdFocus}>
      <div className="modal dialog" role="dialog" aria-modal="true" aria-labelledby={titleId} ref={dialog} tabIndex={-1}>
        <div className="modal-head">
          <h2 className="modal-title" id={titleId}>
            {title}
          </h2>
        </div>
        <div className="modal-body">
          {children}
          {error && (
            <p className="form-error" role="alert">
              <Text>{error}</Text>
            </p>
          )}
          {overdue && (
            <p className="ns-note" role="status">
              {OVERDUE}
            </p>
          )}
        </div>
        <div className="modal-foot">
          <button type="button" className="btn btn-ghost" onClick={close} disabled={!closable} data-autofocus>
            Cancel
          </button>
          <span className="spacer" />
          <button type="button" className={danger ? 'btn btn-danger' : warning ? 'btn btn-warning' : 'btn btn-primary'} onClick={run} disabled={busy || disabled}>
            {confirm}
          </button>
        </div>
      </div>
    </div>
  )
}
