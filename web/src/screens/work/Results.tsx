import WorkMarkdown from './WorkMarkdown'
import { SourceLink, SourceObservation } from './WorkSource'
import { useState, type FormEvent } from 'react'
import { useClient } from '../../app-client'
import { externalUrl, ticketsApi, when, type Criterion, type Ticket } from '../../api/work'
import { Button, Icon, Input, Select, Textarea } from '../../components/ui'
import { useResource } from '../../hooks/useResource'

interface Delivery {
  version: number
  at: number
  actor: string
  result: string
  criteria: Criterion[]
  kind: 'text' | 'external' | 'artifact' | 'local_path' | 'bundle'
  availability: 'available' | 'observed' | 'confirmed' | 'unverified' | 'unavailable' | 'lost' | 'expired'
  href: string | null
  observations?: { url: string; at: number; revision: string; detail: string }[]
  links?: { kind: string; availability: Delivery['availability']; href: string | null }[]
  check: { state: 'available' | 'unavailable' | 'lost'; expires_at: number | null; note: string } | null
}
interface Page {
  results: Delivery[]
  next_before: number | null
}
const availability: Record<Delivery['availability'], string> = {
  available: 'Available',
  observed: 'Provider observation saved',
  confirmed: 'Access confirmed by operator',
  unverified: 'Access unverified',
  unavailable: 'Temporarily unavailable',
  lost: 'Result lost',
  expired: 'Expired',
}
export function externalDelivery(result: string) {
  const urls = result.match(/https?:\/\/[^\s<>"'\u0060\[\]]+/gi) ?? []
  return urls.some((raw) => {
    const value = externalUrl(raw.replace(/[.,;)]+$/, ''))
    if (!value) return false
    const url = new URL(value)
    return !(
      url.origin === window.location.origin &&
      /^\/api\/sessions\/[^/]+\/artifacts\/[^/]+\/\d+$/.test(url.pathname) &&
      !url.search &&
      !url.hash
    )
  })
}
function ResultRecord({ entry }: { entry: Delivery }) {
  const href =
    entry.href?.startsWith('/api/sessions/') && entry.kind === 'artifact'
      ? entry.href
      : entry.href && externalUrl(entry.href)
  const good = ['available', 'observed', 'confirmed'].includes(entry.availability)
  return (
    <div className={'ui-group wk-result' + (good ? ' wk-result-ok' : '')}>
      <div className="ui-row">
        <Icon name={good ? 'check-circle' : entry.availability === 'unverified' ? 'question-mark-circle' : 'exclamation-circle'} variant="16/solid" size={16} />
        <div className="ui-row-text">
          <span className="ui-row-title"><WorkMarkdown>{entry.result}</WorkMarkdown></span>
          <span className="ui-row-desc">{availability[entry.availability]} · Recorded {when(entry.at)}{entry.kind === 'artifact' ? ' · Kept with the publishing session' : entry.kind === 'text' ? ' · Stored on this ticket' : ''}</span>
        </div>
        {href && (
          <div className="ui-row-end">
            <a className="btn btn-secondary btn-sm" href={href} rel="noreferrer">{entry.kind === 'artifact' ? 'Download revision' : 'Open'}</a>
          </div>
        )}
      </div>
      <div className="wk-result-more">
      {entry.links && entry.links.length > 1 && (
        <ul className="wk-plain">
          {entry.links.map((link, i) => {
            const href =
              link.kind === 'artifact' && link.href?.startsWith('/api/sessions/')
                ? link.href
                : link.href && externalUrl(link.href)
            return (
              <li key={i}>
                {href ? (
                  <a href={href} rel="noreferrer">
                    Open result {i + 1}
                  </a>
                ) : (
                  'Result ' + (i + 1)
                )}{' '}
                · {availability[link.availability]}
              </li>
            )
          })}
        </ul>
      )}
      {entry.observations?.map((o) => (
        <details key={o.url}>
          <summary>Provider observation · {when(o.at)}</summary>
          <p><SourceLink url={o.url} /></p>
          <SourceObservation url={o.url} text={o.detail} />
          <p className="wk-muted">The collector read this object. External browser access is unverified.</p>
          <p className="wk-muted">{o.revision}</p>
        </details>
      ))}
      {entry.check && (
        <>
          <WorkMarkdown>{entry.check.note}</WorkMarkdown>
          {entry.check.expires_at != null && <p className="wk-muted">Expires {when(entry.check.expires_at)}</p>}
        </>
      )}
      <details>
        <summary>Completion evidence</summary>
        <ul className="wk-plain">
          {entry.criteria.map((c, i) => (
            <li key={i}>
              <WorkMarkdown>{c.text}</WorkMarkdown>
              {c.evidence && <WorkMarkdown>{c.evidence}</WorkMarkdown>}
            </li>
          ))}
        </ul>
      </details>
      </div>
    </div>
  )
}

export function ResultPanel({
  hat,
  ticket,
  busy,
  update,
}: {
  hat: string
  ticket: Ticket
  busy: boolean
  update: (fields: object, version: number) => Promise<boolean>
}) {
  const client = useClient()
  const path = ticketsApi(hat, ticket.id) + '/results'
  const [before, setBefore] = useState<number | null>(null)
  const page = useResource(
    () => client.request<Page>('GET', path + (before ? '?before=' + before : '')),
    [path, ticket.version, before]
  )
  const [draft, setDraft] = useState<{ version: number; result: string } | null>(null)
  const [state, setState] = useState<'available' | 'unavailable' | 'lost'>('available')
  const [note, setNote] = useState('')
  const [expiry, setExpiry] = useState('')
  async function save(e: FormEvent) {
    e.preventDefault()
    if (!draft || draft.version !== ticket.version) return
    const result = draft.result.trim()
    const saved = await update(
      {
        result,
        ...(externalDelivery(result)
          ? {
              result_check: {
                state,
                note: note.trim(),
                expires_at: expiry ? Math.floor(new Date(expiry).getTime() / 1000) : null,
              },
            }
          : {}),
      },
      draft.version
    )
    if (saved) {
      setDraft(null)
      setBefore(null)
      page.reload()
    }
  }
  const [latest, ...older] = page.data?.results ?? []
  return (
    <section className="wk-sec" aria-label="Results">
      <div className="wk-sec-h">
        <h3>{before ? 'Earlier results' : ticket.status === 'done' ? 'Results' : 'Previous result'}{page.data && page.data.results.length > 0 && <> <span>{page.data.results.length}</span></>}</h3>
        <div className="wk-actions">
          {page.data?.next_before && !before && <button type="button" className="btn btn-link" onClick={() => setBefore(page.data!.next_before)}>Earlier results</button>}
          {before && <button type="button" className="btn btn-link" onClick={() => setBefore(null)}>Latest result</button>}
          <button type="button" className="btn btn-link" onClick={page.reload}>Check availability</button>
        </div>
      </div>
      {page.error && (
        <p role="alert" className="form-error">
          {page.error}
        </p>
      )}
      {latest ? (
        <ResultRecord entry={latest} />
      ) : page.data ? (
        <>
          <WorkMarkdown>{ticket.result}</WorkMarkdown>
          <p className="wk-muted">Availability unverified.</p>
        </>
      ) : (
        <p>Loading recorded result…</p>
      )}
      {older.length > 0 && (
        <details>
          <summary>Earlier records · {older.length}</summary>
          <ul className="wk-plain">
            {older.map((d) => (
              <li key={d.version}>
                <ResultRecord entry={d} />
              </li>
            ))}
          </ul>
        </details>
      )}
      <div className="wk-actions">
        {!before && ticket.status === 'done' && !draft && (
          <Button
            small
            onClick={() => {
              setDraft({ version: ticket.version, result: ticket.result })
              setState('available')
              setNote('')
              setExpiry('')
            }}
          >
            Update result
          </Button>
        )}
      </div>
      {draft && (
        <form className="wk-inline-form" onSubmit={save}>
          <Textarea
            label="Recovered result or current link"
            required
            value={draft.result}
            onChange={(e) => setDraft({ ...draft, result: e.target.value })}
          />
          {externalDelivery(draft.result) && (
            <>
              <Select
                label="Observed availability"
                value={state}
                onChange={(e) => setState(e.target.value as typeof state)}
              >
                <option value="available">I can open this result</option>
                <option value="unavailable">Temporarily unavailable</option>
                <option value="lost">Confirmed lost</option>
              </Select>
              <Input label="What did you verify?" required value={note} onChange={(e) => setNote(e.target.value)} />
              <Input
                type="datetime-local"
                label="Known expiry (optional)"
                value={expiry}
                onChange={(e) => setExpiry(e.target.value)}
              />
            </>
          )}
          {draft.version !== ticket.version && (
            <p className="ui-callout ui-callout-warn">The ticket changed. Cancel and review the current result.</p>
          )}
          <div className="wk-actions">
            <Button type="submit" disabled={busy || draft.version !== ticket.version}>
              Save result record
            </Button>
            <Button onClick={() => setDraft(null)}>Cancel</Button>
          </div>
        </form>
      )}
    </section>
  )
}
