// The pieces every Settings page is made of (redesign 2026-12 §9): a title
// with one sentence, groups of rows with a hint under each label, a switch
// or a control at the row's end, a footer with the buttons, a callout.
import type { ReactNode } from 'react'
import { Icon, type IconName } from '../../components/ui'
import { Link } from '../../router'
import '../../styles/settings.css'

/** `label` names the page as a region, for a page about one thing (a server, a skill). */
export function SettingsPage({ title, lead, action, crumb, children, className = '', label }: { title: ReactNode; lead?: ReactNode; action?: ReactNode; crumb?: { to: string; label: string; here: string }; children: ReactNode; className?: string; label?: string }) {
  return <div className={`sp ${className}`} role={label ? 'region' : undefined} aria-label={label}>
    <header className="sp-head">
      <div className="sp-title">
        {crumb && <nav className="crumb" aria-label="Where you are"><Link to={crumb.to}>{crumb.label}</Link><span aria-hidden="true">/</span><span>{crumb.here}</span></nav>}
        <h1 tabIndex={-1}>{title}</h1>
        {lead && <p>{lead}</p>}
      </div>
      {action && <div className="sp-action">{action}</div>}
    </header>
    {children}
  </div>
}

/** A titled group of rows. `label` names the region when the title is not a plain string. */
export function Group({ title, hint, action, children, foot, label, className = '' }: { title: ReactNode; hint?: ReactNode; action?: ReactNode; children?: ReactNode; foot?: ReactNode; label?: string; className?: string }) {
  return <section className={`sp-sec ${className}`} aria-label={label ?? (typeof title === 'string' ? title : undefined)}>
    <div className="sp-sec-head"><div className="ui-group-head"><h2>{title}</h2>{hint && <p>{hint}</p>}</div>{action}</div>
    {(children || foot) && <div className="ui-group">{children}{foot && <div className="ui-row-foot">{foot}</div>}</div>}
  </section>
}

export function Row({ title, hint, children, icon, className = '', off = false }: { title: ReactNode; hint?: ReactNode; children?: ReactNode; icon?: ReactNode; className?: string; off?: boolean }) {
  return <div className={`ui-row ${off ? 'ui-row-off ' : ''}${className}`}>
    {icon}
    <div className="ui-row-text"><span className="ui-row-title">{title}</span>{hint && <span className="ui-row-desc">{hint}</span>}</div>
    {children && <div className="ui-row-end">{children}</div>}
  </div>
}

export function SwitchRow({ title, hint, checked, onChange, disabled = false, label, icon }: { title: string; hint?: ReactNode; checked: boolean; onChange: (on: boolean) => void; disabled?: boolean; label?: string; icon?: ReactNode }) {
  return <Row title={title} hint={hint} icon={icon}><input className="plain-switch" role="switch" type="checkbox" aria-label={label ?? title} checked={checked} disabled={disabled} onChange={e => onChange(e.target.checked)} /></Row>
}

const CALLOUT_ICON: Record<string, IconName> = { info: 'information-circle', warn: 'shield-exclamation', fail: 'exclamation-circle', wait: 'hand-raised' }
export function Callout({ kind = 'info', children, role }: { kind?: 'info' | 'warn' | 'fail' | 'wait'; children: ReactNode; role?: 'alert' | 'status' }) {
  return <div className={`ui-callout ui-callout-${kind}`} role={role}><Icon name={CALLOUT_ICON[kind]} size={16} /><p>{children}</p></div>
}

/** A segmented choice of a few words. */
export function Seg<T extends string>({ label, value, options, onChange, disabled = false }: { label: string; value: T; options: readonly { value: T; label: ReactNode }[]; onChange: (value: T) => void; disabled?: boolean }) {
  return <div className="ui-seg" role="group" aria-label={label}>{options.map(o => <button key={o.value} type="button" aria-pressed={value === o.value} disabled={disabled} onClick={() => onChange(o.value)}>{o.label}</button>)}</div>
}

/** A short line that confirms or refuses what a row just did. */
export function Outcome({ error, notice }: { error?: string | null; notice?: string | null }) {
  if (!error && !notice) return null
  return error ? <p className="sp-outcome form-error" role="alert"><bdi>{error}</bdi></p> : <p className="sp-outcome" role="status">{notice}</p>
}

/** A square of the hat's colour. */
export function HatDot({ colour, size = 12 }: { colour: string | undefined; size?: number }) {
  return <span className="sp-hat-dot" aria-hidden="true" style={{ width: size, height: size, background: colour ?? 'var(--hn-boundary)' }} />
}
