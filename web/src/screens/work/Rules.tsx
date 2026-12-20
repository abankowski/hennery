import { useState, type FormEvent } from 'react'
import { useClient } from '../../app-client'
import { when, workApi, workLink, type Runner, type Ticket, type WorkRule } from '../../api/work'
import { navigate } from '../../router'
import { useSessionScope } from '../../components/SessionScope'
import { Button, Input, Select, Textarea } from '../../components/ui'
import { useResource, type Resource } from '../../hooks/useResource'
import { useWorkMutation } from './useWorkMutation'
import WorkMarkdown from './WorkMarkdown'

export function TakeOver({
  rules,
  hat,
  project,
  tickets,
  target,
  open,
}: {
  hat: string
  project: string
  tickets: Ticket[]
  rules: WorkRule[]
  target: string
  open: (t: Ticket) => void
}) {
  const action = useWorkMutation()
  const [url, setUrl] = useState('')
  const [scope, setScope] = useState(project)
  const [title, setTitle] = useState('')
  const [ticketId, setTicketId] = useState(target)
  const [ruleId, setRuleId] = useState('')
  const [request, setRequest] = useState('')
  const matchingRules = rules.filter((r) => r.enabled && r.project === scope)
  const selectedRule = matchingRules.find((r) => r.id === ruleId)
  async function submit(e: FormEvent) {
    e.preventDefault()
    const ticket = await action.send<Ticket>('POST', workApi(hat) + '/work-intake', {
      url: url.trim(),
      project: scope.trim(),
      ...(ticketId ? { ticket_id: ticketId } : {}),
      ...(ruleId ? { rule_id: ruleId } : {}),
      ...(!ticketId && request.trim() ? { original_request: request.trim() } : {}),
      ...(title.trim() ? { title: title.trim() } : {}),
    })
    if (ticket) open(ticket)
  }
  return (
    <form className="work-panel work-editor" onSubmit={submit}>
      <h2>Take over existing work</h2>
      <Input label="Source link" type="url" required autoFocus value={url} onChange={(e) => setUrl(e.target.value)} />
      <Input
        label="Project"
        required
        value={scope}
        onChange={(e) => {
          setScope(e.target.value)
          setTicketId('')
          setRuleId('')
        }}
      />
      <Select label="Ticket" value={ticketId} onChange={(e) => setTicketId(e.target.value)}>
        <option value="">Find or create from source</option>
        {tickets
          .filter((t) => t.project === scope && !t.archived)
          .map((t) => (
            <option key={t.id} value={t.id}>
              {t.title}
            </option>
          ))}
      </Select>
      {matchingRules.length > 0 && (
        <Select label="Project rule" value={ruleId} onChange={(e) => setRuleId(e.target.value)}>
          <option value="">Match automatically</option>
          {matchingRules.map((r) => (
            <option key={r.id} value={r.id}>
              {r.name}
            </option>
          ))}
        </Select>
      )}
      {selectedRule && (
        <dl className="work-facts">
          <dt>Finish</dt>
          <dd><WorkMarkdown>{selectedRule.finish}</WorkMarkdown></dd>
          <dt>Permitted actions</dt>
          <dd><WorkMarkdown>{selectedRule.authority}</WorkMarkdown></dd>
        </dl>
      )}
      {!ticketId && (
        <Textarea label="Request (optional)" value={request} onChange={(e) => setRequest(e.target.value)} />
      )}
      {!ticketId && (
        <Input label="Title override (optional)" value={title} onChange={(e) => setTitle(e.target.value)} />
      )}
      <p>Existing tickets are reused. Project rules determine the finish and permitted actions.</p>
      {action.error && (
        <p role="alert" className="form-error">
          {action.error}
        </p>
      )}
      <Button type="submit" variant="primary" disabled={action.busy}>
        Find or create ticket
      </Button>
    </form>
  )
}

export function ProjectRules({
  hat,
  project,
  rules,
  projects,
}: {
  hat: string
  project: string
  rules: Resource<{ rules: WorkRule[] }>
  projects: string[]
}) {
  const client = useClient()
  const inventory = useResource(() => client.request<{ projects: string[] }>('GET', workApi(hat) + '/work/projects'), [hat])
  const scope = project
  const [scopeDraft, setScopeDraft] = useState('')
  const [enterProject, setEnterProject] = useState(false)
  const [newRule, setNewRule] = useState<string | null>(null)
  const [editing, setEditing] = useState<WorkRule | null>(null)
  const all = rules.data?.rules ?? []
  const options = [...new Set(['default', project, ...(inventory.data?.projects ?? []), ...projects, ...all.map((r) => r.project)])].sort()
  return (
    <section className="work-stack">
      <div className="work-row-title">
        <h2>Project rules</h2>
        <Button
          onClick={() => {
            setEditing(null)
            setNewRule(crypto.randomUUID())
          }}
        >
          New rule
        </Button>
      </div>
      <Select
        label="Project"
        value={scope}
        onChange={(e) => navigate(workLink(hat, { view: 'rules', project: e.target.value }))}
      >
        {options.map((p) => (
          <option key={p} value={p}>{p}</option>
        ))}
      </Select>
      {inventory.error && <p role="alert" className="form-error">{inventory.error} <Button onClick={inventory.reload}>Retry projects</Button></p>}
      <Button onClick={() => setEnterProject(!enterProject)}>{enterProject ? 'Cancel new project' : 'Enter a new project'}</Button>
      {enterProject && <form onSubmit={(e) => {
        e.preventDefault()
        if (scopeDraft.trim()) navigate(workLink(hat, { view: 'rules', project: scopeDraft.trim() }))
      }}>
        <Input label="New project name" required value={scopeDraft} onChange={(e) => setScopeDraft(e.target.value)} />
        <Button type="submit" disabled={!scopeDraft.trim()}>Use project</Button>
      </form>}
      {rules.error && (
        <p role="alert" className="form-error">
          {rules.error} <Button onClick={rules.reload}>Retry</Button>
        </p>
      )}
      {(editing || newRule) && (
        <RuleEditor
          key={editing?.id ?? newRule}
          hat={hat}
          id={editing?.id ?? newRule!}
          initial={editing}
          project={scope}
          done={() => {
            setEditing(null)
            setNewRule(null)
            rules.reload()
          }}
        />
      )}
      {all
        .filter((r) => r.project === scope)
        .map((rule) => (
          <section key={rule.id} className="work-panel">
            <div className="work-row-title">
              <h3>{rule.name}</h3>
              <span>{rule.enabled ? 'On' : 'Off'}</span>
            </div>
            <p>
              {rule.repositories?.length ? rule.repositories.join(', ') : rule.source}
              {rule.author && ' · ' + rule.author}
            </p>
            {rule.issue && (
              <p className="work-warning">
                {rule.issue}
                {rule.coverage_gap_since ? ' · Gap since ' + when(rule.coverage_gap_since) : ''}
              </p>
            )}
            <p className="work-meta">
              {rule.last_checked_at ? 'Last checked ' + when(rule.last_checked_at) : 'Awaiting first check'}
              {rule.enabled &&
                rule.next_check_at != null &&
                ' · ' + (rule.next_check_at === 0 ? 'Check due now' : 'Next check ' + when(rule.next_check_at))}
              {rule.coverage_through && ' · Observed through ' + when(rule.coverage_through)}
            </p>
            <dl className="work-facts">
              <dt>Finish</dt>
              <dd><WorkMarkdown>{rule.finish}</WorkMarkdown></dd>
              <dt>Authority</dt>
              <dd><WorkMarkdown>{rule.authority}</WorkMarkdown></dd>
            </dl>
            <Button
              small
              onClick={() => {
                setEditing(rule)
                setNewRule(null)
              }}
            >
              Edit rule
            </Button>
          </section>
        ))}
      {rules.data && !all.some((r) => r.project === scope) && (
        <p className="work-empty">No discovery rules for this project.</p>
      )}
      {scope.trim() && (
        <>
          <RunnerSettings key={'runner:' + scope} hat={hat} project={scope.trim()} />
          <Categories key={'categories:' + scope} hat={hat} project={scope.trim()} />
        </>
      )}
    </section>
  )
}

function RuleEditor({
  hat,
  id,
  initial,
  project,
  done,
}: {
  hat: string
  id: string
  initial: WorkRule | null
  project: string
  done: () => void
}) {
  const action = useWorkMutation()
  const [name, setName] = useState(initial?.name ?? '')
  const [source, setSource] = useState(initial?.source ?? '')
  const [provider, setProvider] = useState<WorkRule['provider']>(initial?.provider ?? 'github')
  const hosts = useSessionScope()?.hosts?.filter((h) => !h.revoked_at && h.default_hat_id === hat) ?? []
  const initialRepos = initial?.repositories?.length ? initial.repositories : initial?.source ? [initial.source] : []
  const [repos, setRepos] = useState(initialRepos.join('\n'))
  const repositories = [...new Set(repos.toLowerCase().split(/[\s,]+/).filter(Boolean))]
  const [access, setAccess] = useState(initial && !initial.observer_host_id ? 'token' : 'host')
  const [host, setHost] = useState(initial?.observer_host_id ?? '')
  const hostAccess = provider === 'github' && access === 'host'
  const [author, setAuthor] = useState(initial?.author ?? '')
  const [finish, setFinish] = useState(initial?.finish ?? '')
  const [authority, setAuthority] = useState(initial?.authority ?? '')
  const [token, setToken] = useState('')
  const [clear, setClear] = useState(false)
  const [existing, setExisting] = useState(initial?.include_existing ?? false)
  const [enabled, setEnabled] = useState(initial?.enabled ?? false)
  function fields() {
    return {
      expected_version: initial?.version ?? 0,
      project,
      name: name.trim(),
      provider,
      source: provider === 'github' ? repositories[0] ?? '' : source.trim(),
      ...(provider === 'github' ? { repositories, observer_host_id: hostAccess ? host : null } : {}),
      author: author.trim(),
      finish: finish.trim(),
      authority: authority.trim(),
      include_existing: existing,
      enabled,
      ...(!hostAccess && (clear ? { token: '' } : token ? { token } : {})),
    }
  }
  const [preview, setPreview] = useState<{
    signature: string
    matches: number
    existing: number
    examples: string[]
    accessible_repositories?: number
    issue: string | null
  } | null>(null)
  const signature = JSON.stringify(fields())
  const freshPreview = preview?.signature === signature ? preview : null
  const needsPreview = enabled && (!initial?.enabled || includeChanges())
  function includeChanges() {
    return (
      (provider === 'github' && (repositories.join(',') !== initialRepos.join(',') || (hostAccess ? host : null) !== (initial?.observer_host_id ?? null))) ||
      existing !== initial?.include_existing ||
      author !== initial?.author ||
      finish !== initial?.finish ||
      authority !== initial?.authority ||
      Boolean(token) ||
      clear
    )
  }
  const [previewing, setPreviewing] = useState(false)
  const previewBlocked = Boolean(freshPreview?.issue && !(provider === 'github' && freshPreview.accessible_repositories))
  let submitLabel = 'Save rule'
  if (previewing) submitLabel = 'Checking source…'
  else if (needsPreview) {
    if (previewBlocked) submitLabel = 'Retry preview'
    else if (freshPreview) submitLabel = initial?.enabled ? 'Confirm changes' : 'Confirm and enable'
    else submitLabel = initial ? 'Preview changes' : 'Preview first review'
  }
  async function runPreview() {
    setPreviewing(true)
    try {
      const result = await action.send<{ matches: number; existing: number; examples: string[]; accessible_repositories?: number; issue: string | null }>(
        'POST',
        workApi(hat) + '/work-rules/preview',
        { id, ...fields() },
        false
      )
      if (result) setPreview({ ...result, signature })
    } finally {
      setPreviewing(false)
    }
  }
  async function save(e: FormEvent) {
    e.preventDefault()
    if (needsPreview && (!freshPreview || previewBlocked)) {
      await runPreview()
      return
    }
    const result = await action.send('PUT', workApi(hat) + '/work-rules/' + encodeURIComponent(id), fields(), false)
    if (result !== undefined) done()
  }
  return (
    <form className="work-panel work-editor" onSubmit={save}>
      <h3>{initial ? 'Edit rule' : 'New rule'}</h3>
      <Input label="Rule name" required value={name} onChange={(e) => setName(e.target.value)} />
      <Select
        label="Source type"
        disabled={Boolean(initial)}
        value={provider}
        onChange={(e) => {
          setProvider(e.target.value as WorkRule['provider'])
          setToken('')
          setClear(false)
        }}
      >
        <option value="github">GitHub pull requests</option>
        <option value="feed">HTTPS feed</option>
      </Select>
      {provider === 'github' ? (
        <>
          <Textarea label="Repositories (owner/repo, one per line)" required value={repos} onChange={(e) => setRepos(e.target.value)} />
          <Select label="GitHub access" value={access} onChange={(e) => {
            setAccess(e.target.value)
            setToken('')
            setClear(false)
          }}>
            <option value="host">GitHub CLI on a host</option>
            <option value="token">Collector read token</option>
          </Select>
          {hostAccess && (
            <Select label="Observer host" hint={hosts.length ? undefined : 'Choose a paired host whose default hat is this hat.'} required value={host} onChange={(e) => setHost(e.target.value)}>
              <option value="">Choose host</option>
              {hosts.map((h) => (
                <option key={h.host_id} value={h.host_id}>{h.name}{h.connected ? '' : ' · offline'}</option>
              ))}
            </Select>
          )}
        </>
      ) : <Input
        label="Feed URL"
        disabled={Boolean(initial)}
        required
        value={source}
        onChange={(e) => setSource(e.target.value)}
      />}
      <Input label="Author filter (optional)" value={author} onChange={(e) => setAuthor(e.target.value)} />
      <Textarea label="Expected finish" required value={finish} onChange={(e) => setFinish(e.target.value)} />
      <Textarea label="Permitted actions" required value={authority} onChange={(e) => setAuthority(e.target.value)} />
      {!hostAccess && <Input
        required={provider === 'github' && !initial?.has_token}
        label={
          initial?.has_token
            ? 'Replace read token (optional)'
            : provider === 'github'
              ? 'GitHub read token'
              : 'Read token (optional)'
        }
        type="password"
        autoComplete="new-password"
        value={token}
        disabled={clear}
        onChange={(e) => setToken(e.target.value)}
      />}
      {!hostAccess && initial?.has_token && (
        <label className="work-check">
          <input type="checkbox" checked={clear} onChange={(e) => setClear(e.target.checked)} />
          Remove stored token
        </label>
      )}
      <label className="work-check">
        <input type="checkbox" checked={existing} onChange={(e) => setExisting(e.target.checked)} />
        Include existing open objects in first review
      </label>
      <label className="work-check">
        <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
        Enable discovery
      </label>
      {previewing && <p role="status">Checking {provider === 'github' ? 'repositories' : 'the feed'} for matching work…</p>}
      {freshPreview && (
        <section className="work-next" aria-label="First review preview">
          <h3>First review</h3>
          <p>
            {freshPreview.matches} matching objects · {freshPreview.existing} already tracked
          </p>
          {provider === 'github' && freshPreview.accessible_repositories !== undefined && (
            <p>{freshPreview.accessible_repositories} of {repositories.length} repositories checked</p>
          )}
          {freshPreview.examples.length > 0 && (
            <ul>
              {freshPreview.examples.map((s) => (
                <li key={s}>{s}</li>
              ))}
            </ul>
          )}
          {freshPreview.issue && <p className="work-warning" role="alert">{freshPreview.issue}</p>}
          {freshPreview.issue && !previewBlocked && <Button disabled={action.busy} onClick={() => void runPreview()}>Retry preview</Button>}
        </section>
      )}
      {initial?.enabled && !enabled && <p>Already accepted tickets keep running.</p>}
      {action.error && (
        <p role="alert" className="form-error">
          {action.error}
        </p>
      )}
      <div className="work-actions">
        <Button
          type="submit"
          variant="primary"
          disabled={!project.trim() || action.busy}
        >
          {submitLabel}
        </Button>
        <Button disabled={action.busy} onClick={done}>
          Cancel
        </Button>
      </div>
    </form>
  )
}

function RunnerSettings({ hat, project }: { hat: string; project: string }) {
  const client = useClient()
  const path = workApi(hat) + '/work/runner?' + new URLSearchParams({ project })
  // Resource uses null for its loading sentinel; wrap the valid "unconfigured" response.
  const runner = useResource(async () => ({ runner: await client.request<Runner | null>('GET', path) }), [hat, project])
  return (
    <details className="work-panel">
      <summary>
        Execution settings ·{' '}
        {runner.data
          ? runner.data.runner?.enabled
            ? 'enabled'
            : 'disabled'
          : runner.error
            ? 'unavailable'
            : 'loading'}
      </summary>
      {runner.error && (
        <p className="form-error" role="alert">
          {runner.error} <Button onClick={runner.reload}>Retry</Button>
        </p>
      )}
      {runner.data && (
        <RunnerForm
          path={path}
          key={runner.data.runner?.revision ?? 0}
          value={runner.data.runner}
          reload={runner.reload}
        />
      )}
    </details>
  )
}
function RunnerForm({ path, value, reload }: { path: string; value: Runner | null; reload: () => void }) {
  const scope = useSessionScope()
  const hosts = scope?.hosts?.filter((h) => !h.revoked_at) ?? []
  const action = useWorkMutation()
  const [host, setHost] = useState(value?.host_id ?? '')
  const [cwd, setCwd] = useState(value?.cwd ?? '')
  const [agent, setAgent] = useState(value?.agent ?? '')
  const [enabled, setEnabled] = useState(value?.enabled ?? false)
  const [concurrency, setConcurrency] = useState(value?.concurrency ?? 1)
  const [notice, setNotice] = useState('')
  async function save(e: FormEvent) {
    e.preventDefault()
    setNotice('')
    const saved = await action.send(
      'PUT',
      path,
      { revision: value?.revision ?? 0, host_id: host, cwd: cwd.trim(), agent: agent.trim(), enabled, concurrency },
      false
    )
    if (saved !== undefined) {
      setNotice('Execution settings saved.')
      reload()
    }
  }
  return (
    <form className="work-editor" onSubmit={save}>
      <Select label="Execution host" value={host} required onChange={(e) => setHost(e.target.value)}>
        <option value="">Choose host</option>
        {hosts.map((h) => (
          <option key={h.host_id} value={h.host_id}>
            {h.name}
            {h.connected ? '' : ' · offline'}
          </option>
        ))}
      </Select>
      <Input label="Working directory" required value={cwd} onChange={(e) => setCwd(e.target.value)} />
      <Input label="Agent profile" required value={agent} onChange={(e) => setAgent(e.target.value)} />
      <Input
        type="number"
        label="Concurrent attempts"
        required
        min={1}
        max={8}
        value={concurrency}
        onChange={(e) => setConcurrency(Number(e.target.value))}
      />
      <label className="work-check">
        <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} />
        Automatically launch sessions for this project
      </label>
      {action.error && (
        <p role="alert" className="form-error">
          {action.error}
        </p>
      )}
      {notice && <p role="status">{notice}</p>}
      <Button type="submit" disabled={action.busy}>
        Save execution settings
      </Button>
    </form>
  )
}

function Categories({ hat, project }: { hat: string; project: string }) {
  const client = useClient()
  const action = useWorkMutation()
  const endpoint = workApi(hat) + '/ticket-categories'
  const catalog = useResource(
    () =>
      client.request<{ labels: string[]; milestones: string[] }>(
        'GET',
        endpoint + '?' + new URLSearchParams({ project })
      ),
    [hat, project]
  )
  const [kind, setKind] = useState<'label' | 'milestone'>('label')
  const [name, setName] = useState('')
  const [op, setOp] = useState('create')
  const [next, setNext] = useState('')
  const [notice, setNotice] = useState('')
  const values = (kind === 'label' ? catalog.data?.labels : catalog.data?.milestones) ?? []
  async function save(e: FormEvent) {
    e.preventDefault()
    setNotice('')
    const saved = await action.send('POST', endpoint, {
      project,
      kind,
      name: name.trim(),
      action: op,
      ...(op === 'rename' ? { new_name: next.trim() } : {}),
    })
    if (saved !== undefined) {
      setName('')
      setNext('')
      catalog.reload()
      setNotice('Project categories updated.')
    }
  }
  return (
    <details className="work-panel">
      <summary>Project labels and milestones</summary>
      {catalog.error && (
        <p className="form-error" role="alert">
          {catalog.error} <Button onClick={catalog.reload}>Retry</Button>
        </p>
      )}
      <form className="work-editor" onSubmit={save}>
        <div className="work-grid">
          <Select
            label="Category"
            value={kind}
            onChange={(e) => {
              setKind(e.target.value as typeof kind)
              setName('')
            }}
          >
            <option value="label">Label</option>
            <option value="milestone">Milestone</option>
          </Select>
          <Select
            label="Action"
            value={op}
            onChange={(e) => {
              setOp(e.target.value)
              setName('')
            }}
          >
            <option value="create">Create</option>
            <option value="rename">Rename</option>
            <option value="delete">Remove</option>
          </Select>
        </div>
        {op === 'create' ? (
          <Input label="Name" required value={name} onChange={(e) => setName(e.target.value)} />
        ) : (
          <Select label="Name" required value={name} onChange={(e) => setName(e.target.value)}>
            <option value="">Choose {kind}</option>
            {values.map((v) => (
              <option key={v}>{v}</option>
            ))}
          </Select>
        )}
        {op === 'rename' && <Input label="New name" required value={next} onChange={(e) => setNext(e.target.value)} />}
        {op === 'delete' && <p>This removes the {kind} from tickets in this project.</p>}
        {action.error && (
          <p className="form-error" role="alert">
            {action.error}
          </p>
        )}
        {notice && <p role="status">{notice}</p>}
        <Button type="submit" disabled={action.busy}>
          {op === 'create' ? 'Create' : op === 'rename' ? 'Rename' : 'Remove'} {kind}
        </Button>
      </form>
    </details>
  )
}
