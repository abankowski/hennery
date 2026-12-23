// A dialog with a title, a close button and an optional footer (redesign
// 2026-12: New ticket, New source, New hat, Add a host). The same frame as
// the New session dialog: a scrim and a card; focus stays inside and goes
// back where it was on close. On a phone it is a sheet on the whole screen.
import { useEffect, useId, useRef, type ReactNode } from 'react'
import { Icon, OVERDUE, useModalLayer, useOverdue } from './ui'

/** `busy`: a save is running; Escape and the close button do nothing until it
 *  ends, or until it has run so long (`BUSY_LIMIT_MS`) that its outcome is
 *  unknown: then the dialog says so and can be closed. */
export default function Dialog({ title, wide = false, busy = false, onClose, children, footer, returnTo }: { title: string; wide?: boolean; busy?: boolean; onClose: () => void; children: ReactNode; footer?: ReactNode; returnTo?: HTMLElement | null }) {
  const dialog = useRef<HTMLDivElement>(null)
  const { trap, holdFocus } = useModalLayer(dialog)
  const titleId = useId()
  const overdue = useOverdue(busy)
  const closable = !busy || overdue
  // The buttons were disabled while busy, so focus may have left them: the
  // dialog takes it, and Escape closes.
  useEffect(() => { if (overdue) dialog.current?.focus() }, [overdue])
  useEffect(() => {
    const before = returnTo ?? document.activeElement as HTMLElement | null
    const marked = dialog.current?.querySelector<HTMLElement>('[data-autofocus]')
    const first = marked ?? dialog.current?.querySelector<HTMLElement>('input:not([type=hidden]), textarea, select, button:not(.modal-x)')
    ;(first ?? dialog.current)?.focus()
    return () => { if (before?.isConnected && before !== document.body) before.focus() }
    // Mount only: where focus came from is fixed then.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  return (
    <div className="overlay ns-scrim wk-scrim" onMouseDown={holdFocus}>
      <div ref={dialog} className={'dlg wk-dlg' + (wide ? ' wk-dlg-wide' : '')} role="dialog" aria-labelledby={titleId} aria-modal="true" tabIndex={-1} onKeyDown={event => { if (!event.defaultPrevented) trap(event, onClose, closable) }}>
        <header className="dlg-h">
          <h2 id={titleId} className="t-title">{title}</h2>
          <button type="button" className="btn btn-ghost btn-icon modal-x" aria-label="Close" disabled={!closable} onClick={onClose}><Icon name="x-mark" size={18} /></button>
        </header>
        <div className="dlg-b wk-dlg-b">
          {children}
          {overdue && <p className="ns-note" role="status"><Icon name="clock" size={16} /><span>{OVERDUE}</span></p>}
        </div>
        {footer && <footer className="wk-dlg-f">{footer}</footer>}
      </div>
    </div>
  )
}
