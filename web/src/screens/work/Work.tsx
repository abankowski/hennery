import { useEffect, useState } from 'react'
import { useClient } from '../../app-client'
import {
  listTickets,
  priorityLabels,
  shortId,
  statusLabel,
  workApi,
  workLink,
  type Runner,
  type Ticket,
  type WorkRule,
} from '../../api/work'
import { useSessionScope } from '../../components/SessionScope'
import { Button, Input, Select, Textarea } from '../../components/ui'
import { useResource } from '../../hooks/useResource'
import { Link, navigate, useLocation } from '../../router'
import { TicketDetail, TicketEditor, TicketBadge } from './Ticket'
import { ProjectRules, TakeOver } from './Rules'
import { useWorkMutation } from './useWorkMutation'
import WorkMarkdown from './WorkMarkdown'
import '../../styles/work.css'

export default function Work() {
  const scope = useSessionScope()
  const { search } = useLocation()
  const params = new URLSearchParams(search)
  const hats = scope?.hats
  const hat = params.get('hat') || scope?.hat || hats?.find((h) => h.default_for_new_hosts)?.id || hats?.[0]?.id
  if (!hats)
    return (
      <p className="work-loading" role="status">
        Loading hats…
      </p>
    )
  const known = hats.find((h) => h.id === hat)
  if (!known || !hat)
    return (
      <section className="work-page">
        <h1>Work</h1>
        <p role="status">Choose an available hat to see its tickets.</p>
        {hats.map((h) => (
          <Link key={h.id} to={workLink(h.id)}>
            {h.name}
          </Link>
        ))}
      </section>
    )
  return (
    <section className="work-page">
      <div className="work-heading">
        <h1>Work</h1>
        <Select label="Hat" value={hat} onChange={(e) => navigate(workLink(e.target.value))}>
          {hats.map((h) => (
            <option key={h.id} value={h.id}>
              {h.name}
            </option>
          ))}
        </Select>
      </div>
      <WorkBody key={hat} hat={hat} params={params} />
    </section>
  )
}

function WorkBody({ hat, params }: { hat: string; params: URLSearchParams }) {
  const client = useClient()
  const list = useResource(() => listTickets(client, hat), [hat], true)
  const rules = useResource(() => client.request<{ rules: WorkRule[] }>('GET', workApi(hat) + '/work-rules'), [hat])
  const { reload } = list
  const reloadRules = rules.reload
  useEffect(() => {
    const refresh = () => {
      if (!document.hidden) {
        reload()
        reloadRules()
      }
    }
    const timer = window.setInterval(refresh, 15000)
    window.addEventListener('focus', refresh)
    return () => {
      clearInterval(timer)
      window.removeEventListener('focus', refresh)
    }
  }, [reload, reloadRules])
  if (list.accessDenied)
    return (
      <p className="work-warning" role="alert">
        {list.error || 'Checking access…'}{' '}
        <Button small onClick={reload}>
          Retry
        </Button>
      </p>
    )
  const view = params.get('view')
  const id = params.get('ticket')
  const project = params.get('project') || 'default'
  const parent = params.get('parent')
  function open(t: Ticket) {
    reload()
    navigate(workLink(hat, { ticket: t.id }))
  }
  const back = <Link to={workLink(hat)}>← All tickets</Link>
  return (
    <>
      {list.error && (
        <p className="form-error" role="alert">
          {list.error}{' '}
          <Button small onClick={reload}>
            Retry list
          </Button>
        </p>
      )}
      {view === 'rules' ? (
        <>
          {back}
          <ProjectRules
            key={project}
            hat={hat}
            project={project}
            rules={rules}
            projects={unique((list.data ?? []).map((t) => t.project))}
          />
        </>
      ) : view === 'take' ? (
        <>
          {back}
          <TakeOver
            rules={rules.data?.rules ?? []}
            hat={hat}
            project={project}
            tickets={list.data ?? []}
            target={params.get('target') ?? ''}
            open={open}
          />
        </>
      ) : view === 'new' ? (
        <>
          {back}
          <TicketEditor
            key={hat + (parent ?? '')}
            hat={hat}
            parent={parent}
            project={project}
            tickets={list.data ?? []}
            saved={open}
            cancel={() => navigate(workLink(hat, parent ? { ticket: parent } : {}))}
          />
        </>
      ) : id ? (
        <>
          {back}
          <TicketDetail key={id} hat={hat} id={id} list={list.data ?? []} onChange={reload} />
        </>
      ) : (
        <TicketList
          hat={hat}
          tickets={list.data}
          reload={reload}
          rules={rules.data?.rules ?? []}
          rulesError={rules.error}
        />
      )}
    </>
  )
}
function unique(values: string[]) {
  return [...new Set(values)].sort((a, b) => a.localeCompare(b))
}
const tabs = ['All tickets', 'Needs you', 'Changes', 'Archive'] as const
const quickRequestAuthority = 'Carry this request to a verified result. For a pull request, address feedback, repair CI and merge only after current required approvals, checks and resolved conversations. Respect narrower instructions and repository protections.'

function QuickRequest({ hat, project, saved }: { hat: string; project: string; saved: (t: Ticket) => void }) {
  const client = useClient()
  const policy = useResource(async () => ({
    runner: await client.request<Runner | null>('GET', workApi(hat) + '/work/runner?' + new URLSearchParams({ project })),
  }), [hat, project])
  const authority = policy.data?.runner?.quick_request_authority || quickRequestAuthority
  const [request, setRequest] = useState('')
  const action = useWorkMutation()
  return (
    <form className="work-editor work-panel" onSubmit={async (event) => {
      event.preventDefault()
      const original = request.trim()
      if (!original || !policy.data || policy.error) return
      const title = Array.from(original.split(/\r?\n/, 1)[0]).slice(0, 100).join('')
      const ticket = await action.send<Ticket>('POST', workApi(hat) + '/tickets', {
        title, original_request: original, provisional_title: true, authority, project, expected_runner_revision: policy.data.runner?.revision ?? 0,
      })
      if (ticket) saved(ticket)
      else policy.reload()
    }}>
      <Textarea label="Quick request" hint={policy.data ? authority : undefined} placeholder="Task name, ticket key, PR number or instructions" required
        rows={2} value={request} onChange={(e) => setRequest(e.target.value)} />
      {policy.error && <p role="alert">{policy.error} <Button type="button" onClick={policy.reload}>Reload project settings</Button></p>}
      {action.error && <p role="alert" className="form-error">{action.error}</p>}
      <Button type="submit" variant="primary" disabled={action.busy || !request.trim() || !policy.data || !!policy.error}>Add to Work</Button>
    </form>
  )
}
function TicketList({
  hat,
  tickets,
  rules,
  rulesError,
  reload,
}: {
  hat: string
  tickets: Ticket[] | null
  rules: WorkRule[]
  rulesError: string | null
  reload: () => void
}) {
  const [tab, setTab] = useState<(typeof tabs)[number]>('All tickets')
  const [project, setProject] = useState('')
  const [label, setLabel] = useState('')
  const [milestone, setMilestone] = useState('')
  const [status, setStatus] = useState('')
  const [priority, setPriority] = useState('')
  const [query, setQuery] = useState('')
  const [reviewMessage, setReviewMessage] = useState('')
  const action = useWorkMutation()
  const projects = unique((tickets ?? []).map((t) => t.project))
  const inProject = (tickets ?? []).filter((t) => !project || t.project === project)
  const milestoneTickets = inProject.filter((t) => t.milestone === milestone)
  const text = query.trim().toLocaleLowerCase()
  const matches = inProject.filter(
    (t) =>
      (!status || t.status === status) &&
      (!priority || t.priority === Number(priority)) &&
      (!label || t.labels.includes(label)) &&
      (!milestone || t.milestone === milestone) &&
      (!text ||
        [t.id, t.title, t.original_request, t.description, t.next_action].some((s) =>
          s.toLocaleLowerCase().includes(text)
        ))
  )
  const inTab = (name: typeof tab, t: Ticket) => {
    if (name === 'Archive') return t.archived
    if (name === 'Changes') return t.reviewed_version < t.version
    if (name === 'Needs you') return !t.archived && t.status === 'blocked'
    return !t.archived || Boolean(text)
  }
  const shown = matches.filter((t) => inTab(tab, t))
  const gaps = rules.filter((rule) => rule.enabled && rule.issue && (!project || rule.project === project))
  const newPath = workLink(hat, { view: 'new', ...(project ? { project } : {}) })
  const rulesPath = workLink(hat, { view: 'rules', ...(project ? { project } : {}) })
  async function markReviewed() {
    // Limit each acknowledgement to reviewed rows and versions visible in this snapshot.
    const snapshot = shown.map((t) => ({ id: t.id, version: t.version }))
    const clientPath = workApi(hat) + '/tickets/reviewed'
    const batch = snapshot.slice(0, 200)
    const saved = await action.send('POST', clientPath, { tickets: batch }, false)
    if (saved === undefined) return
    setReviewMessage('Review list refreshed.')
    reload()
  }
  return (
    <>
      <QuickRequest key={hat + '/' + project} hat={hat} project={project || 'default'} saved={(ticket) => {
        reload()
        navigate(workLink(hat, { ticket: ticket.id }))
      }} />
      <div className="work-actions">
        <Link className="btn btn-secondary" to={newPath}>
          New ticket
        </Link>
        <Link className="btn btn-secondary" to={workLink(hat, { view: 'take', ...(project ? { project } : {}) })}>
          Take over
        </Link>
        <Link className="btn btn-secondary" to={rulesPath}>
          Project rules
        </Link>
      </div>
      {gaps.length > 0 && (
        <p className="work-warning">
          {gaps[0].issue} <Link to={rulesPath}>Review rule coverage</Link>
        </p>
      )}
      {rulesError && (
        <p className="form-error" role="status">
          Rule coverage could not be checked. <Link to={rulesPath}>Project rules</Link>
        </p>
      )}
      <div className="work-tabs" aria-label="Ticket views">
        {tabs.map((name) => (
          <button
            key={name}
            type="button"
            className="btn"
            aria-pressed={tab === name}
            onClick={() => {
              setTab(name)
              setReviewMessage('')
            }}
          >
            {name} {tickets && <span>{matches.filter((t) => inTab(name, t)).length}</span>}
          </button>
        ))}
      </div>
      <div className="work-tools">
        <Input
          type="search"
          label="Find tickets"
          placeholder="Title, ID or description"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <details className="work-filters">
          <summary>Filters{[project, status, label, milestone, priority].some(Boolean) ? ' · active' : ''}</summary>
          <div className="work-grid">
            <Select
              label="Project"
              value={project}
              onChange={(e) => {
                setProject(e.target.value)
                setLabel('')
                setMilestone('')
              }}
            >
              <option value="">All projects</option>
              {projects.map((p) => (
                <option key={p}>{p}</option>
              ))}
            </Select>
            <Select label="State" value={status} onChange={(e) => setStatus(e.target.value)}>
              <option value="">All states</option>
              {Object.entries(statusLabel).map(([v, n]) => (
                <option value={v} key={v}>
                  {n}
                </option>
              ))}
            </Select>
            <Select label="Priority" value={priority} onChange={(e) => setPriority(e.target.value)}>
              <option value="">All priorities</option>
              {priorityLabels.map((s, i) => (
                <option key={s} value={i}>
                  {s}
                </option>
              ))}
            </Select>
            <Select label="Label" value={label} onChange={(e) => setLabel(e.target.value)}>
              <option value="">All labels</option>
              {unique(inProject.flatMap((t) => t.labels)).map((n) => (
                <option key={n}>{n}</option>
              ))}
            </Select>
            <Select label="Milestone" value={milestone} onChange={(e) => setMilestone(e.target.value)}>
              <option value="">All milestones</option>
              {unique(inProject.flatMap((t) => (t.milestone ? [t.milestone] : []))).map((n) => (
                <option key={n}>{n}</option>
              ))}
            </Select>
          </div>
        </details>
      </div>
      {milestone && (
        <p className="work-meta">
          {milestone} · {milestoneTickets.filter((t) => t.status === 'done').length} of {milestoneTickets.length}{' '}
          completed
        </p>
      )}
      {tab === 'Changes' && shown.length > 0 && (
        <Button disabled={action.busy} onClick={() => void markReviewed()}>
          Mark {Math.min(200, shown.length)} reviewed
        </Button>
      )}
      {action.error && (
        <p role="alert" className="form-error">
          {action.error}
        </p>
      )}
      {reviewMessage && !action.error && <p role="status">{reviewMessage}</p>}
      {!tickets ? (
        <p role="status">Loading tickets…</p>
      ) : shown.length === 0 ? (
        <p className="work-empty">
          {tab === 'Needs you' ? 'No tickets need your decision.' : 'No tickets in this view.'}
        </p>
      ) : (
        <ul className="work-list">
          {shown.map((t) => (
            <li key={t.id}>
              <Link to={workLink(hat, { ticket: t.id })}>
                <div className="work-row-title">
                  <strong>{t.title}</strong>
                  <TicketBadge status={t.status} />
                </div>
                <div className="work-meta">
                  <span title={t.id}>{shortId(t.id)}</span>
                  <span>{t.project}</span>
                  {t.milestone && <span>{t.milestone}</span>}
                  {t.labels.map((l) => (
                    <span className="work-label" key={l}>
                      {l}
                    </span>
                  ))}
                </div>
              </Link>
              {t.next_action && <WorkMarkdown>{t.next_action}</WorkMarkdown>}
            </li>
          ))}
        </ul>
      )}
    </>
  )
}
