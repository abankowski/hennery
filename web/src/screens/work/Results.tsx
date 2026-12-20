import WorkMarkdown from './WorkMarkdown'
import { SourceLink, SourceObservation } from './WorkSource'
import { useState, type FormEvent } from 'react'
import { useClient } from '../../app-client'
import { externalUrl, ticketsApi, when, type Criterion, type Ticket } from '../../api/work'
import { Button, Input, Select, Textarea } from '../../components/ui'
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
  return (
    <>
      <p>
        <strong>{availability[entry.availability]}</strong> · Recorded {when(entry.at)}
      </p>
      <WorkMarkdown>{entry.result}</WorkMarkdown>
      {href && (
        <a href={href} rel="noreferrer">
          {entry.kind === 'artifact' ? 'Download revision' : 'Open external result'}
        </a>
      )}
      {entry.links && entry.links.length > 1 && (
        <ul className="work-plain">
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
          <p className="work-meta">The collector read this object. External browser access is unverified.</p>
          <p className="work-meta">{o.revision}</p>
        </details>
      ))}
      {entry.kind === 'artifact' && <p className="work-meta">Retained with the publishing session.</p>}
      {entry.kind === 'text' && <p className="work-meta">Stored on this ticket.</p>}
      {entry.check && (
        <>
          <WorkMarkdown>{entry.check.note}</WorkMarkdown>
          {entry.check.expires_at != null && <p className="work-meta">Expires {when(entry.check.expires_at)}</p>}
        </>
      )}
      <details>
        <summary>Completion evidence</summary>
        <ul className="work-plain">
          {entry.criteria.map((c, i) => (
            <li key={i}>
              <WorkMarkdown>{c.text}</WorkMarkdown>
              {c.evidence && <WorkMarkdown>{c.evidence}</WorkMarkdown>}
            </li>
          ))}
        </ul>
      </details>
    </>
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
    <section className="work-panel">
      <h3>{before ? 'Earlier results' : ticket.status === 'done' ? 'Result' : 'Previous result'}</h3>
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
          <p className="work-meta">Availability unverified.</p>
        </>
      ) : (
        <p>Loading recorded result…</p>
      )}
      {older.length > 0 && (
        <details>
          <summary>Earlier records · {older.length}</summary>
          <ul className="work-plain">
            {older.map((d) => (
              <li key={d.version}>
                <ResultRecord entry={d} />
              </li>
            ))}
          </ul>
        </details>
      )}
      <div className="work-actions">
        <Button small onClick={page.reload}>
          Check availability
        </Button>
        {page.data?.next_before && (
          <Button small onClick={() => setBefore(page.data!.next_before)}>
            Older records
          </Button>
        )}
        {before && (
          <Button small onClick={() => setBefore(null)}>
            Latest result
          </Button>
        )}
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
        <form className="work-editor" onSubmit={save}>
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
            <p className="work-warning">The ticket changed. Cancel and review the current result.</p>
          )}
          <div className="work-actions">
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
