import type { ReactNode } from 'react'
import { setAppearance, useAppearance, type Preference } from '../lib/theme'
import '../styles/auth.css'

const PREFERENCES: readonly { value: Preference; label: string }[] = [
  { value: 'system', label: 'System' },
  { value: 'light', label: 'Light' },
  { value: 'dark', label: 'Dark' },
]

/** The theme switch at the foot of a sign-in card (redesign 2026-12 §2). */
export function ThemeSwitch() {
  const { preference } = useAppearance()
  return (
    <div className="ui-seg" role="group" aria-label="Theme">
      {PREFERENCES.map((p) => (
        <button key={p.value} type="button" aria-pressed={preference === p.value} onClick={() => setAppearance(p.value)}>
          {p.label}
        </button>
      ))}
    </div>
  )
}

/** One centred card with the H mark (redesign 2026-12 §2): sign-in, setup,
 *  and the collector not answering. The theme switch sits below it. */
export function AuthCard({ title, lead, children }: { title: string; lead?: ReactNode; children?: ReactNode }) {
  return (
    <div className="auth">
      <main className="auth-c">
        <img src="/favicon.svg" alt="" width={44} height={44} />
        <h1>{title}</h1>
        {lead !== undefined && <p className="auth-l">{lead}</p>}
        {children}
      </main>
      <footer>
        <ThemeSwitch />
      </footer>
    </div>
  )
}
