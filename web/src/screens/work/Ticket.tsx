import WorkMarkdown from './WorkMarkdown'
import { SourceLink, SourceObservation } from './WorkSource'
import { useEffect, useState, type FormEvent } from 'react'
import { useClient } from '../../app-client'
import {
  execApi,
  priorityLabels,
  shortId,
  statusLabel,
  ticketsApi,
  workApi,
  when,
  workLink,
  type Criterion,
  type Execution,
  type OperatorInstruction,
  type Ticket,
  type TicketFields,
  type TicketStatus,
} from '../../api/work'
import { Button, Input, Select, Textarea } from '../../components/ui'
import { useResource } from '../../hooks/useResource'
import { Link, navigate } from '../../router'
import ConfirmDialog from '../../components/ConfirmDialog'
import { useWorkMutation } from './useWorkMutation'
import { ResultPanel, externalDelivery } from './Results'

export function TicketBadge({ status }: { status: TicketStatus }) {
  return <span className={'work-badge work-state-' + status}>{statusLabel[status]}</span>
}

function AttemptSession({ sessionId, label = 'Open session' }: { sessionId: string | null; label?: string }) {
  return sessionId ? (
    <Link to={'/sessions/' + encodeURIComponent(sessionId)}>{label}</Link>
  ) : (
    <span>Session deleted</span>
  )
}

const splitLines = (s: string) =>
  s
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
export function TicketEditor({
  hat,
  ticket,
  project,
  parent,
  tickets,
  saved,
  cancel,
}: {
  hat: string
  ticket?: Ticket
  project: string
  parent: string | null
  tickets: Ticket[]
  saved: (t: Ticket) => void
  cancel: () => void
}) {
  const action = useWorkMutation()
  const [title, setTitle] = useState(ticket?.title ?? '')
  const [description, setDescription] = useState(ticket?.description ?? '')
  const [authority, setAuthority] = useState(ticket?.authority ?? '')
  const [verifyAccess, setVerifyAccess] = useState(
    Boolean(ticket?.require_operator_access || tickets.find((t) => t.id === parent)?.require_operator_access)
  )
  const [criteria, setCriteria] = useState(ticket?.criteria.map((c) => c.text).join('\n') ?? '')
  const [steps, setSteps] = useState(ticket?.steps.map((s) => s.text).join('\n') ?? '')
  const [labels, setLabels] = useState(ticket?.labels.join(', ') ?? '')
  const [milestone, setMilestone] = useState(ticket?.milestone ?? '')
  const [projectName, setProjectName] = useState(ticket?.project ?? project)
  const client = useClient()
  const [catalogProject, setCatalogProject] = useState(projectName)
  const catalog = useResource(
    () =>
      client.request<{ labels: string[]; milestones: string[] }>(
        'GET',
        workApi(hat) + '/ticket-categories?' + new URLSearchParams({ project: catalogProject })
      ),
    [hat, catalogProject]
  )
  const [parentId, setParent] = useState(ticket?.parent_id ?? parent ?? '')
  const [priority, setPriority] = useState(ticket?.priority ?? 2)
  const [dependencies, setDependencies] = useState<string[]>(ticket?.dependencies ?? [])
  const scopeChanged =
    ticket &&
    (verifyAccess !== Boolean(ticket.require_operator_access) ||
      authority.trim() !== ticket.authority ||
      title.trim() !== ticket.title ||
      description.trim() !== ticket.description ||
      JSON.stringify(splitLines(criteria)) !== JSON.stringify(ticket.criteria.map((c) => c.text)))
  const [confirmed, setConfirmed] = useState(false)
  const ancestors = new Map(tickets.map((t) => [t.id, t.parent_id]))
  function eligibleParent(t: Ticket) {
    if (t.project !== projectName) return false
    const seen = new Set<string>()
    let next: string | null = t.id
    while (next) {
      if (next === ticket?.id || seen.has(next)) return false
      seen.add(next)
      next = ancestors.get(next) ?? null
    }
    return true
  }
  async function submit(e: FormEvent) {
    e.preventDefault()
    const value: TicketFields = {
      title: title.trim(),
      description: description.trim(),
      project: projectName.trim() || 'default',
      priority,
      dependencies,
      parent_id: parentId || null,
      milestone: milestone.trim() || null,
      labels: [
        ...new Set(
          labels
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean)
        ),
      ],
      criteria: splitLines(criteria).map((text) => ticket?.criteria.find((c) => c.text === text) ?? { text }),
      steps: splitLines(steps).map((text) => ticket?.steps.find((s) => s.text === text) ?? { text, done: false }),
    }
    const { project: targetProject, ...editable } = value
    const result = await action.send<Ticket>(ticket ? 'PATCH' : 'POST', ticketsApi(hat, ticket?.id), {
      ...editable,
      authority: authority.trim(),
      require_operator_access: verifyAccess,
      ...(ticket
        ? { expected_version: ticket.version, scope_confirmed: Boolean(scopeChanged && confirmed) }
        : { project: targetProject }),
    })
    if (result) saved(result)
  }
  return (
    <form className="work-editor work-panel" onSubmit={submit}>
      <h2>{ticket ? 'Edit ticket' : parent ? 'New sub-ticket' : 'New ticket'}</h2>
      <Input label="Title" autoFocus required value={title} onChange={(e) => setTitle(e.target.value)} />
      <details open={ticket ? true : undefined}>
        <summary>Ticket details</summary>
        <div className="work-stack">
          <Textarea label="Description" rows={4} value={description} onChange={(e) => setDescription(e.target.value)} />
          <Textarea
            label="Acceptance criteria"
            hint="One condition per line."
            rows={3}
            value={criteria}
            onChange={(e) => setCriteria(e.target.value)}
          />
          <Textarea
            label="Permitted external actions"
            hint="Leave empty to require permission for external actions."
            value={authority}
            onChange={(e) => setAuthority(e.target.value)}
          />
          <label className="work-check">
            <input type="checkbox" checked={verifyAccess} onChange={(e) => setVerifyAccess(e.target.checked)} />
            Require me to verify access to external results
          </label>
          <Textarea
            label="Steps"
            hint="One step per line."
            rows={3}
            value={steps}
            onChange={(e) => setSteps(e.target.value)}
          />
          <div className="work-grid">
            <Input
              label="Project"
              list="work-projects"
              disabled={Boolean(ticket || parent)}
              value={projectName}
              onBlur={() => setCatalogProject(projectName.trim() || 'default')}
              onChange={(e) => {
                setProjectName(e.target.value)
                setParent('')
              }}
            />
            <datalist id="work-projects">
              {[...new Set(tickets.map((t) => t.project))].map((s) => (
                <option key={s}>{s}</option>
              ))}
            </datalist>
            <Select label="Priority" value={priority} onChange={(e) => setPriority(Number(e.target.value))}>
              {priorityLabels.map((s, i) => (
                <option key={s} value={i}>
                  {s}
                </option>
              ))}
            </Select>
            <Input
              label="Labels"
              hint="Separate labels with commas."
              value={labels}
              onChange={(e) => setLabels(e.target.value)}
            />
            {catalog.data?.labels.some(
              (l) =>
                !labels
                  .split(',')
                  .map((s) => s.trim())
                  .includes(l)
            ) && (
              <Select
                label="Add project label"
                value=""
                onChange={(e) => setLabels([labels.trim(), e.target.value].filter(Boolean).join(', '))}
              >
                <option value="">Choose label</option>
                {catalog.data.labels
                  .filter(
                    (l) =>
                      !labels
                        .split(',')
                        .map((s) => s.trim())
                        .includes(l)
                  )
                  .map((l) => (
                    <option key={l}>{l}</option>
                  ))}
              </Select>
            )}
            <datalist id="work-milestones">
              {catalog.data?.milestones.map((m) => (
                <option key={m}>{m}</option>
              ))}
            </datalist>
            <Input
              label="Milestone"
              list="work-milestones"
              value={milestone}
              onChange={(e) => setMilestone(e.target.value)}
            />
          </div>
          <Select label="Parent ticket" value={parentId} onChange={(e) => setParent(e.target.value)}>
            <option value="">None</option>
            {tickets.filter(eligibleParent).map((t) => (
              <option key={t.id} value={t.id}>
                {t.title}
              </option>
            ))}
          </Select>
          <Select
            label="Dependencies"
            multiple
            value={dependencies}
            onChange={(e) => setDependencies(Array.from(e.target.selectedOptions, (option) => option.value))}
          >
            {tickets
              .filter((t) => t.id !== ticket?.id)
              .map((t) => (
                <option key={t.id} value={t.id}>
                  {t.title}
                </option>
              ))}
          </Select>
        </div>
      </details>
      {scopeChanged && (
        <label className="work-check">
          <input type="checkbox" checked={confirmed} onChange={(e) => setConfirmed(e.target.checked)} />
          Confirm the updated scope, authority and acceptance criteria
        </label>
      )}
      {action.error && (
        <p className="form-error" role="alert">
          {action.error}
        </p>
      )}
      <div className="work-actions">
        <Button
          type="submit"
          variant="primary"
          disabled={action.busy || !title.trim() || Boolean(scopeChanged && !confirmed)}
        >
          {ticket ? 'Save changes' : 'Create ticket'}
        </Button>
        <Button disabled={action.busy} onClick={cancel}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

function Criteria({
  version,
  entries,
  disabled,
  update,
}: {
  version: number
  entries: Criterion[]
  disabled: boolean
  update: (v: Criterion[], expectedVersion: number) => Promise<boolean>
}) {
  const [editing, setEditing] = useState<{ index: number; version: number } | null>(null)
  const [value, setValue] = useState('')
  return (
    <section className="work-panel">
      <h3>Acceptance criteria</h3>
      {entries.length === 0 ? (
        <p>No criteria recorded.</p>
      ) : (
        <ul className="work-plain">
          {entries.map((c, i) => (
            <li key={i}>
              <WorkMarkdown inline>{c.text}</WorkMarkdown>
              {c.evidence && <WorkMarkdown>{c.evidence}</WorkMarkdown>}
              {editing?.index === i ? (
                <form
                  onSubmit={async (e) => {
                    e.preventDefault()
                    if (editing.version !== version) return
                    if (
                      await update(
                        entries.map((item, j) => (j === i ? { ...item, evidence: value.trim() || null } : item)),
                        editing.version
                      )
                    )
                      setEditing(null)
                  }}
                >
                  <Textarea label="Evidence" value={value} onChange={(e) => setValue(e.target.value)} />
                  {editing.version !== version && (
                    <p className="work-warning">This ticket changed. Cancel and select the current criterion.</p>
                  )}
                  <Button type="submit" disabled={disabled || editing.version !== version}>
                    Save evidence
                  </Button>
                  <Button onClick={() => setEditing(null)}>Cancel</Button>
                </form>
              ) : (
                <Button
                  small
                  disabled={disabled}
                  onClick={() => {
                    setEditing({ index: i, version })
                    setValue(c.evidence ?? '')
                  }}
                >
                  {c.evidence ? 'Edit evidence' : 'Add evidence'}
                </Button>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  )
}

function NextRoundInstructions({
  hat,
  ticket,
  instructions,
  accepted,
}: {
  hat: string
  ticket: Ticket
  instructions: OperatorInstruction[]
  accepted: (t: Ticket) => void
}) {
  const action = useWorkMutation()
  const [text, setText] = useState('')
  const [startNow, setStartNow] = useState(false)
  const [baseVersion, setBaseVersion] = useState<number | null>(null)
  const canStart = ticket.status === 'waiting' || ticket.status === 'paused'
  const stale = baseVersion !== null && baseVersion !== ticket.version
  async function send(mode: 'append' | 'replace') {
    const updated = await action.send<Ticket>('POST', execApi(hat, ticket.id) + '/instruction', {
      expected_version: baseVersion ?? ticket.version,
      mode,
      text: text.trim(),
      start_now: canStart && startNow,
    })
    if (updated) {
      setText('')
      setStartNow(false)
      setBaseVersion(null)
      accepted(updated)
    }
  }
  return (
    <section className="work-panel work-editor" aria-labelledby="next-round-heading">
      <h3 id="next-round-heading">Instructions for the next round</h3>
      {instructions.length > 0 ? (
        <ol className="work-instructions">
          {instructions.map((i) => (
            <li key={i.version}>
              <WorkMarkdown>{i.text}</WorkMarkdown>
            </li>
          ))}
        </ol>
      ) : (
        <p className="work-meta">No instructions yet. The next session follows the ticket and its last checkpoint.</p>
      )}
      {action.error && (
        <p className="form-error" role="alert">
          {action.error}
        </p>
      )}
      <Textarea
        label="Instruction"
        hint={
          ticket.status === 'working'
            ? 'The working session picks this up at its next report. Later sessions always receive it.'
            : 'The next session receives this with the ticket.'
        }
        value={text}
        onChange={(e) => {
          setText(e.target.value)
          if (baseVersion === null) setBaseVersion(ticket.version)
        }}
      />
      {canStart && (
        <label className="work-check">
          <input type="checkbox" checked={startNow} onChange={(e) => setStartNow(e.target.checked)} />
          Start the next round now
        </label>
      )}
      {stale ? (
        <div className="work-actions">
          <p className="work-warning">The ticket changed while you were writing. Review it, then send again.</p>
          <Button onClick={() => setBaseVersion(ticket.version)}>Keep my text</Button>
        </div>
      ) : (
        <div className="work-actions">
          <Button disabled={action.busy || !text.trim()} onClick={() => void send('append')}>
            Add to next round
          </Button>
          <Button disabled={action.busy || !text.trim()} onClick={() => void send('replace')}>
            Replace instructions
          </Button>
        </div>
      )}
    </section>
  )
}

export function TicketDetail({
  hat,
  id,
  list,
  onChange,
}: {
  hat: string
  id: string
  list: Ticket[]
  onChange: () => void
}) {
  const client = useClient()
  const ticket = useResource(() => client.request<Ticket>('GET', ticketsApi(hat, id)), [hat, id], true)
  const execution = useResource(() => client.request<Execution>('GET', execApi(hat, id) + '/execution'), [hat, id])
  const sources = useResource(
    () =>
      client.request<{
        sources: {
          url: string
          external_owner: string | null
          observation: string
          issue?: string | null
          coverage_gap_since?: number | null
          last_checked_at?: number | null
          handoff_required?: boolean
          can_take_over?: boolean
          snapshot?: string
        }[]
      }>('GET', ticketsApi(hat, id) + '/sources'),
    [hat, id]
  )
  const [edit, setEdit] = useState<Ticket | null>(null)
  const [answer, setAnswer] = useState('')
  const [resolution, setResolution] = useState('')
  const [stop, setStop] = useState<{
    generation: number
    version: number
    evidence: string
    confirmed: boolean
  } | null>(null)
  const [baseVersion, setBaseVersion] = useState<number | null>(null)
  const [transition, setTransition] = useState<{ status: TicketStatus; version: number } | null>(null)
  const [reason, setReason] = useState('')
  const [verification, setVerification] = useState('')
  const [expiry, setExpiry] = useState('')
  const [notice, setNotice] = useState('')
  const [handoff, setHandoff] = useState<{ url: string; version: number; snapshot: string } | null>(null)
  const [deleting, setDeleting] = useState<number | null>(null)
  const action = useWorkMutation()
  const { reload } = ticket
  const reloadExecution = execution.reload
  const reloadSources = sources.reload
  useEffect(() => {
    const refresh = () => {
      if (!document.hidden) {
        reload()
        reloadExecution()
        reloadSources()
      }
    }
    const timer = window.setInterval(refresh, 12000)
    window.addEventListener('focus', refresh)
    return () => {
      clearInterval(timer)
      window.removeEventListener('focus', refresh)
    }
  }, [reload, reloadExecution, reloadSources])
  function accepted(t: Ticket) {
    ticket.set(t)
    reload()
    reloadExecution()
    onChange()
    setEdit(null)
    setNotice('Ticket updated.')
  }
  async function patch(t: Ticket, fields: object, version = t.version) {
    const updated = await action.send<Ticket>('PATCH', ticketsApi(hat, id), { ...fields, expected_version: version })
    if (updated) accepted(updated)
    return updated
  }
  const t = ticket.data
  if (!t)
    return (
      <p role="status">
        {ticket.error || 'Loading ticket…'} {ticket.error && <Button onClick={reload}>Retry</Button>}
      </p>
    )
  if (edit)
    return (
      <>
        {edit.version !== t.version && (
          <p className="work-warning">This ticket changed while you were editing. Cancel to see the latest version.</p>
        )}
        <TicketEditor
          hat={hat}
          ticket={edit}
          project={edit.project}
          parent={edit.parent_id}
          tickets={list}
          saved={accepted}
          cancel={() => setEdit(null)}
        />
      </>
    )
  const children = list.filter((child) => child.parent_id === id)
  const parent = list.find((item) => item.id === t.parent_id)
  const attempts = [...(execution.data?.attempts ?? [])].sort((a, b) => b.generation - a.generation)
  const current = attempts[0]
  const uncertain = Boolean(execution.data?.uncertain_effect)
  const previousAnswer = execution.data?.previous_answer
  const sessionActive =
    t.status === 'working' || ['reserved', 'starting', 'running', 'stopping'].includes(current?.phase ?? '')
  const resolvingPause = t.status === 'paused' && uncertain
  const question =
    t.status === 'blocked'
      ? t.next_action
      : resolvingPause
        ? 'Verify the outcome of the previous external action before resuming.'
        : ''
  function startTransition(status: TicketStatus) {
    setTransition({ status, version: t!.version })
    setReason('')
    setVerification('')
    setExpiry('')
  }
  return (
    <article className="work-detail">
      <div className="work-ticket-header">
        <div className="work-meta">
          <span title={id}>{shortId(id)}</span>
          <TicketBadge status={t.status} />
          <span>{t.project}</span>
        </div>
        <h2>{t.title}</h2>
        <div className="work-meta">
          <span>{priorityLabels[t.priority] ?? 'Normal'} priority</span>
          {t.milestone && <span>{t.milestone}</span>}
          {t.labels.map((l) => (
            <span className="work-label" key={l}>
              {l}
            </span>
          ))}
        </div>
      </div>
      {(ticket.error || action.error || execution.error) && (
        <p className="form-error" role="alert">
          {action.error || ticket.error || execution.error}{' '}
          <Button
            small
            onClick={() => {
              reload()
              reloadExecution()
            }}
          >
            Refresh
          </Button>
        </p>
      )}
      {t.status === 'blocked' && execution.data?.runtime_question && (
        <section className="work-panel work-question">
          <h3>Your decision</h3>
          <WorkMarkdown>{question}</WorkMarkdown>
          <Link to={'/sessions/' + encodeURIComponent(execution.data.runtime_question.session_id)}>
            Answer in session
          </Link>
        </section>
      )}
      {question && execution.data && !execution.data.runtime_question && !execution.data.stop_verification && (
        <form
          className="work-question work-panel"
          onSubmit={async (e) => {
            e.preventDefault()
            if ((baseVersion !== null && baseVersion !== t.version) || (uncertain && !resolution)) return
            const updated = await action.send<Ticket>('POST', execApi(hat, id) + '/answer', {
              expected_version: baseVersion ?? t.version,
              answer: answer.trim(),
              ...(uncertain ? { effect_resolution: resolution } : {}),
            })
            if (updated) {
              setResolution('')
              setAnswer('')
              setBaseVersion(null)
              accepted(updated)
            }
          }}
        >
          <h3>Your decision</h3>
          <WorkMarkdown>{question}</WorkMarkdown>
          {uncertain && (
            <Select
              label="Verified external outcome"
              required
              value={resolution}
              onChange={(e) => {
                setResolution(e.target.value)
                if (baseVersion === null) setBaseVersion(t.version)
              }}
            >
              <option value="">Choose observed outcome</option>
              <option value="verified_applied">The action took effect</option>
              <option value="verified_not_applied">The action did not take effect</option>
              <option value="verified_safe_retry">Repeating the action is safe</option>
            </Select>
          )}
          {previousAnswer && !uncertain && !answer && baseVersion === null && (
            <section>
              <h4>Previous answer</h4>
              <WorkMarkdown>{previousAnswer.answer}</WorkMarkdown>
              <Button type="button" disabled={action.busy} onClick={async () => {
                const updated = await action.send<Ticket>('POST', execApi(hat, id) + '/answer', {
                  expected_version: t.version,
                  previous_answer_version: previousAnswer.version,
                })
                if (updated) accepted(updated)
              }}>Resume with previous answer</Button>
            </section>
          )}
          <Textarea
            label="Answer"
            value={answer}
            required
            onChange={(e) => {
              setAnswer(e.target.value)
              if (baseVersion === null) setBaseVersion(t.version)
            }}
          />
          {baseVersion !== null && baseVersion !== t.version ? (
            <Button
              onClick={() => {
                setResolution('')
                setAnswer('')
                setBaseVersion(null)
              }}
            >
              Review changed question
            </Button>
          ) : (
            <Button
              type="submit"
              variant="primary"
              disabled={action.busy || !answer.trim() || Boolean(uncertain && !resolution)}
            >
              {resolvingPause ? 'Resolve and resume' : 'Submit answer'}
            </Button>
          )}
        </form>
      )}
      {t.result && (
        <ResultPanel
          hat={hat}
          ticket={t}
          busy={action.busy}
          update={async (fields, version) => Boolean(await patch(t, fields, version))}
        />
      )}
      {execution.data?.reason && <div className="work-meta"><WorkMarkdown>{execution.data.reason}</WorkMarkdown></div>}
      {t.next_action && !question && (
        <section className="work-next">
          <h3>Next move</h3>
          <WorkMarkdown>{t.next_action}</WorkMarkdown>
          {current?.next_check && <p>Next check {when(current.next_check)}</p>}
        </section>
      )}
      {current && (
        <p className="work-meta">
          {t.status === 'working' && current.phase === 'running' ? 'Working session' : 'Latest attempt'} ·{' '}
          {current.phase} · <AttemptSession sessionId={current.session_id} />
        </p>
      )}
      {current?.checkpoint && (
        <details className="work-panel">
          <summary>Last checkpoint</summary>
          <WorkMarkdown>{current.checkpoint}</WorkMarkdown>
        </details>
      )}
      {execution.data?.enabled === false && ['queued', 'working', 'waiting'].includes(t.status) && (
        <p className="work-warning">
          Automatic execution is disabled.{' '}
          <Link to={workLink(hat, { view: 'rules', project: t.project })}>Execution settings</Link>
        </p>
      )}
      {execution.data?.stop_verification && (
        <section className="work-panel">
          <h3>Verify previous session stopped</h3>
          <AttemptSession
            sessionId={execution.data.stop_verification.session_id}
            label="Inspect the previous session"
          />
          {stop ? (
            <form
              className="work-editor"
              onSubmit={async (e) => {
                e.preventDefault()
                if (
                  !stop.confirmed ||
                  !stop.evidence.trim() ||
                  stop.generation !== execution.data?.stop_verification?.generation ||
                  stop.version !== t.version
                )
                  return
                const updated = await action.send<Ticket>('POST', execApi(hat, id) + '/confirm-stop', {
                  confirmed: true,
                  generation: stop.generation,
                  expected_version: stop.version,
                  evidence: stop.evidence.trim(),
                })
                if (updated) {
                  setStop(null)
                  accepted(updated)
                }
              }}
            >
              <Textarea
                label="Evidence that the session stopped"
                required
                value={stop.evidence}
                onChange={(e) => setStop({ ...stop, evidence: e.target.value })}
              />
              <label className="work-check">
                <input
                  type="checkbox"
                  required
                  checked={stop.confirmed}
                  onChange={(e) => setStop({ ...stop, confirmed: e.target.checked })}
                />
                I verified the previous process can no longer act
              </label>
              {stop.version !== t.version && (
                <p className="work-warning">The ticket changed. Cancel and review the current attempt.</p>
              )}
              <div className="work-actions">
                <Button
                  type="submit"
                  disabled={
                    !stop.confirmed ||
                    !stop.evidence.trim() ||
                    action.busy ||
                    stop.version !== t.version ||
                    execution.data.stop_verification.generation !== stop.generation
                  }
                >
                  Confirm previous session stopped
                </Button>
                <Button onClick={() => setStop(null)}>Cancel</Button>
              </div>
            </form>
          ) : (
            <Button
              onClick={() =>
                setStop({
                  generation: execution.data!.stop_verification!.generation,
                  version: t.version,
                  evidence: '',
                  confirmed: false,
                })
              }
            >
              Record stop verification
            </Button>
          )}
        </section>
      )}
      {!['done', 'cancelled'].includes(t.status) && execution.data && (
        <NextRoundInstructions
          hat={hat}
          ticket={t}
          instructions={execution.data.instructions ?? []}
          accepted={accepted}
        />
      )}
      {notice && <p role="status">{notice}</p>}
      <div className="work-actions">
        <Button onClick={() => setEdit(t)}>Edit ticket</Button>
        {!['done', 'cancelled', 'paused'].includes(t.status) && (
          <Button disabled={action.busy} onClick={() => startTransition('paused')}>
            Pause
          </Button>
        )}
        {['paused', 'done', 'cancelled'].includes(t.status) && !resolvingPause && (
          <Button disabled={action.busy} onClick={() => startTransition('queued')}>
            {t.status === 'paused' ? 'Resume' : 'Reopen'}
          </Button>
        )}
        {!['done', 'cancelled'].includes(t.status) && (
          <>
            <Button disabled={action.busy} onClick={() => startTransition('done')}>
              Complete
            </Button>
            <Button disabled={action.busy} onClick={() => startTransition('cancelled')}>
              Cancel ticket
            </Button>
          </>
        )}
        {['done', 'cancelled'].includes(t.status) && (
          <Button disabled={action.busy} onClick={() => void patch(t, { archived: !t.archived })}>
            {t.archived ? 'Restore from archive' : 'Archive'}
          </Button>
        )}
        <Button disabled={action.busy} onClick={() => setDeleting(t.version)}>
          Delete ticket
        </Button>
      </div>
      {deleting !== null && (
        <ConfirmDialog
          title="Delete this ticket?"
          confirm="Delete ticket"
          danger
          disabled={sessionActive}
          action={async () => {
            await client.request(
              'DELETE',
              execApi(hat, id) + '?' + new URLSearchParams({ expected_version: String(deleting) })
            )
            onChange()
            navigate(workLink(hat))
          }}
          onClose={() => setDeleting(null)}
        >
          {sessionActive ? (
            <p>A session is still working on this ticket. Pause it and wait until the session stops.</p>
          ) : (
            <p>
              Remove <bdi>{t.title}</bdi> with its history, checkpoints and instructions. This cannot be undone.
              Rules will not recreate a ticket for its linked source; linking that source again resumes tracking.
            </p>
          )}
        </ConfirmDialog>
      )}
      {transition && (
        <form
          className="work-panel work-editor"
          onSubmit={async (e) => {
            e.preventDefault()
            const update = await patch(
              t,
              {
                status: transition.status,
                ...(transition.status === 'done'
                  ? {
                      result: reason.trim(),
                      ...(externalDelivery(reason) && verification.trim()
                        ? {
                            result_check: {
                              state: 'available',
                              note: verification.trim(),
                              expires_at: expiry ? Math.floor(new Date(expiry).getTime() / 1000) : null,
                            },
                          }
                        : {}),
                    }
                  : { next_action: reason.trim() }),
                ...(transition.status === 'queued' ? { archived: false } : {}),
              },
              transition.version
            )
            if (update) setTransition(null)
          }}
        >
          <h3>{statusLabel[transition.status]}</h3>
          <Textarea
            required
            label={transition.status === 'done' ? 'Result and evidence' : 'Reason or next move'}
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
          {transition.status === 'done' && externalDelivery(reason) && (
            <>
              <Input
                label="Confirm access to the external result"
                hint="A current GitHub observation can confirm access automatically. Otherwise open each link and record what you verified."
                required={Boolean(t.require_operator_access || expiry)}
                value={verification}
                onChange={(e) => setVerification(e.target.value)}
              />
              <Input
                label="Known expiry (optional)"
                type="datetime-local"
                value={expiry}
                onChange={(e) => setExpiry(e.target.value)}
              />
            </>
          )}
          <div className="work-actions">
            <Button type="submit" variant="primary" disabled={action.busy || !reason.trim()}>
              Confirm
            </Button>
            <Button onClick={() => setTransition(null)}>Back</Button>
          </div>
        </form>
      )}
      {t.description && (
        <section className="work-panel">
          <h3>Description</h3>
          <WorkMarkdown>{t.description}</WorkMarkdown>
        </section>
      )}
      <Criteria
        entries={t.criteria}
        version={t.version}
        disabled={action.busy}
        update={async (criteria, version) => Boolean(await patch(t, { criteria }, version))}
      />
      <section className="work-panel">
        <h3>
          Steps{' '}
          <small>
            {t.steps.filter((s) => s.done).length}/{t.steps.length}
          </small>
        </h3>
        {t.steps.map((s, i) => (
          <label className="work-check" key={i}>
            <input
              type="checkbox"
              checked={s.done}
              disabled={action.busy}
              onChange={(e) =>
                void patch(t, {
                  steps: t.steps.map((step, j) => (j === i ? { ...step, done: e.target.checked } : step)),
                })
              }
            />
            <WorkMarkdown inline>{s.text}</WorkMarkdown>
          </label>
        ))}
        <Button small onClick={() => setEdit(t)}>
          Edit steps
        </Button>
      </section>
      <section className="work-panel">
        <h3>
          Sub-tickets{' '}
          <small>
            {children.filter((c) => c.status === 'done').length}/{children.length}
          </small>
        </h3>
        {t.parent_id && (
          <p>
            Parent · <Link to={workLink(hat, { ticket: t.parent_id })}>{parent?.title || shortId(t.parent_id)}</Link>
          </p>
        )}
        <ul className="work-plain">
          {children.map((c) => (
            <li key={c.id}>
              <Link to={workLink(hat, { ticket: c.id })}>{c.title}</Link> <TicketBadge status={c.status} />
            </li>
          ))}
        </ul>
        <Link to={workLink(hat, { view: 'new', parent: id, project: t.project })}>Add sub-ticket</Link>
      </section>
      {t.dependencies?.length > 0 && (
        <section className="work-panel">
          <h3>Dependencies</h3>
          <ul>
            {t.dependencies.map((dep) => (
              <li key={dep}>
                <Link to={workLink(hat, { ticket: dep })}>
                  {list.find((other) => other.id === dep)?.title ?? shortId(dep)}
                </Link>{' '}
                {t.dependency_blockers?.find((b) => b.id === dep) && <span>· Pending</span>}
              </li>
            ))}
          </ul>
        </section>
      )}
      <details className="work-panel">
        <summary>Scope and authority</summary>
        <dl className="work-facts">
          <dt>Original request</dt>
          <dd><WorkMarkdown>{t.original_request || t.title}</WorkMarkdown></dd>
          <dt>Permitted actions</dt>
          <dd><WorkMarkdown>{t.authority || 'External actions require permission.'}</WorkMarkdown></dd>
        </dl>
      </details>
      <section className="work-panel">
        <h3>Linked work</h3>
        {sources.error && (
          <p className="form-error" role="status">
            {sources.error}{' '}
            <Button small onClick={sources.reload}>
              Retry sources
            </Button>
          </p>
        )}
        <ul className="work-plain">
          {sources.data?.sources.map((s) => (
            <li key={s.url}>
              <SourceLink url={s.url} />
              {s.external_owner && <p>External steward · {s.external_owner}</p>}
              {s.observation && <SourceObservation url={s.url} text={s.observation} />}
              {s.issue && (
                <p className="work-warning">
                  {s.issue}
                  {s.coverage_gap_since && ' · Coverage gap since ' + when(s.coverage_gap_since)}
                </p>
              )}
              {s.last_checked_at && <p className="work-meta">Last observed {when(s.last_checked_at)}</p>}
              {s.handoff_required && !s.can_take_over && <p>Awaiting external handoff.</p>}
              {s.can_take_over &&
                s.snapshot &&
                (handoff?.url === s.url ? (
                  <div className="work-actions">
                    <p>Assign responsibility for this source to this ticket?</p>
                    <Button
                      disabled={action.busy || handoff.version !== t.version || handoff.snapshot !== s.snapshot}
                      onClick={async () => {
                        const result = await action.send('POST', ticketsApi(hat, id) + '/sources/handoff', {
                          url: s.url,
                          expected_version: handoff.version,
                          snapshot: handoff.snapshot,
                          confirmed: true,
                        })
                        if (result !== undefined) {
                          setHandoff(null)
                          reload()
                          reloadSources()
                          onChange()
                        }
                      }}
                    >
                      Confirm handoff
                    </Button>
                    <Button onClick={() => setHandoff(null)}>Back</Button>
                  </div>
                ) : (
                  <Button small onClick={() => setHandoff({ url: s.url, snapshot: s.snapshot!, version: t.version })}>
                    Take responsibility
                  </Button>
                ))}
            </li>
          ))}
        </ul>
        <Link to={workLink(hat, { view: 'take', project: t.project, target: t.id })}>Link existing work</Link>
      </section>
      {t.source && !sources.data?.sources.some((s) => s.url === t.source?.url) && (
        <section className="work-panel">
          <h3>Source</h3>
          <SourceLink url={t.source.url} />
        </section>
      )}
      <details className="work-panel">
        <summary>Execution and attempts · {attempts.length}</summary>
        {execution.data && <p>{execution.data.enabled ? 'Automatic execution enabled' : 'Project runner disabled'}</p>}
        <ol className="work-plain">
          {attempts.map((a) => (
            <li key={a.generation}>
              <strong>
                Attempt {a.generation} · {a.phase}
              </strong>
              <p>
                {when(a.started_at)} · <AttemptSession sessionId={a.session_id} />
              </p>
              {a.checkpoint && (
                <details>
                  <summary aria-label={`Checkpoint for attempt ${a.generation}`}>Checkpoint</summary>
                  <WorkMarkdown>{a.checkpoint}</WorkMarkdown>
                </details>
              )}
            </li>
          ))}
        </ol>
      </details>
      <TicketHistory hat={hat} ticket={t} />
    </article>
  )
}

function TicketHistory({ hat, ticket }: { hat: string; ticket: Ticket }) {
  const client = useClient()
  const [before, setBefore] = useState<number | null>(null)
  type Page = { history: NonNullable<Ticket['history']>; next_before: number | null }
  const page = useResource(
    async () =>
      before
        ? client.request<Page>(
            'GET',
            ticketsApi(hat, ticket.id) + '/history?' + new URLSearchParams({ before: String(before), limit: '100' })
          )
        : { history: [], next_before: null },
    [hat, ticket.id, before]
  )
  const entries = before ? (page.data?.history ?? []) : (ticket.history ?? [])
  const next = before ? page.data?.next_before : entries.length === 200 ? entries[199].version : null
  return (
    <details className="work-panel">
      <summary>Ticket history</summary>
      {page.error && (
        <p role="alert" className="form-error">
          {page.error}{' '}
          <Button small onClick={page.reload}>
            Retry history
          </Button>
        </p>
      )}
      <ol className="work-plain">
        {entries.map((h) => (
          <li key={h.version}>
            <WorkMarkdown>{h.summary}</WorkMarkdown>
            <div className="work-meta">
              {h.actor} · {when(h.at)}
            </div>
          </li>
        ))}
      </ol>
      {next && (
        <Button small onClick={() => setBefore(next)}>
          Earlier changes
        </Button>
      )}
      {before && (
        <Button small onClick={() => setBefore(null)}>
          Latest changes
        </Button>
      )}
    </details>
  )
}
