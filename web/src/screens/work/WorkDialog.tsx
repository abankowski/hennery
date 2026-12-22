// A dialog of the Work screen (redesign §7: New ticket, New source, Add
// source, Manage labels). The same frame as the New session dialog: a scrim,
// a card with a title and a close button; focus stays inside and goes back
// where it was on close. On a phone it is a sheet on the whole screen.
import { useEffect, useId, useRef, type ReactNode } from 'react'
import { Icon, useModalLayer } from '../../components/ui'

export default function WorkDialog({ title, wide = false, onClose, children, footer }: { title: string; wide?: boolean; onClose: () => void; children: ReactNode; footer?: ReactNode }) {
  const dialog = useRef<HTMLDivElement>(null)
  const { trap, holdFocus } = useModalLayer(dialog)
  const titleId = useId()
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null
    const first = dialog.current?.querySelector<HTMLElement>('[data-autofocus], input:not([type=hidden]), textarea, select, button:not(.modal-x)')
    ;(first ?? dialog.current)?.focus()
    return () => { if (before?.isConnected && before !== document.body) before.focus() }
  }, [])
  return (
    <div className="overlay ns-scrim wk-scrim" onMouseDown={holdFocus}>
      <div ref={dialog} className={'dlg wk-dlg' + (wide ? ' wk-dlg-wide' : '')} role="dialog" aria-labelledby={titleId} aria-modal="true" tabIndex={-1} onKeyDown={event => { if (!event.defaultPrevented) trap(event, onClose) }}>
        <header className="dlg-h">
          <h2 id={titleId} className="t-title">{title}</h2>
          <button type="button" className="btn btn-ghost btn-icon modal-x" aria-label="Close" onClick={onClose}><Icon name="x-mark" size={18} /></button>
        </header>
        <div className="dlg-b wk-dlg-b">{children}</div>
        {footer && <footer className="wk-dlg-f">{footer}</footer>}
      </div>
    </div>
  )
}
