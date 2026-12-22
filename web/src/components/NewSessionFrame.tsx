// The New session dialog's frame (redesign §6): a card over the session list
// with a title row and a close button; the screen inside owns the form, its
// footer and every choice.
import { useEffect, useRef, type ReactNode } from 'react'
import { launcherReturn, navigate } from '../router'
import { Icon, useModalLayer } from './ui'
import Sessions from '../screens/Sessions'

/** The id the form's `aria-labelledby` points at. */
export const NEW_SESSION_TITLE = 'new-session-title'

export default function NewSessionFrame({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null), closing = useRef(false)
  const { trap, holdFocus } = useModalLayer(ref)
  const close = () => { closing.current = true; navigate(launcherReturn(), { replace: true }) }
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null
    ref.current?.focus()
    const observer = new MutationObserver(() => {
      if (document.activeElement !== ref.current) return
      ref.current?.querySelector<HTMLElement>('input:not([disabled]), textarea:not([disabled])')?.focus()
    })
    if (ref.current) observer.observe(ref.current, { childList: true, subtree: true })
    return () => {
      observer.disconnect()
      if (!closing.current) return
      requestAnimationFrame(() => {
        if (before?.isConnected && before !== document.body) before.focus()
        else { const heading = document.querySelector<HTMLElement>('main h1'); if (heading) { heading.tabIndex = -1; heading.focus() } }
      })
    }
  }, [])
  return <><div inert aria-hidden="true"><Sessions /></div><div className="overlay ns-scrim" onMouseDown={holdFocus}><div ref={ref} className="dlg ns-dlg" role="dialog" aria-labelledby={NEW_SESSION_TITLE} aria-modal="true" tabIndex={-1} onKeyDown={event => {
    if (event.defaultPrevented) return
    // The inner picker handles this Escape before React updates its expanded
    // attribute. A second, unhandled Escape still dismisses the route frame.
    if (event.key === 'Escape' && event.target instanceof HTMLElement && event.target.closest('[role="combobox"][aria-expanded="true"], [role="listbox"]')) return
    trap(event, close)
  }}>
    <header className="dlg-h">
      <h2 id={NEW_SESSION_TITLE} className="t-title">New session</h2>
      <button type="button" className="btn btn-ghost btn-icon modal-x" aria-label="Close new session" onClick={close}><Icon name="x-mark" size={18} /></button>
    </header>
    {children}
  </div></div></>
}
