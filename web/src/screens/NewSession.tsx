import WhereItWorks, { COMMIT, PrepFailed, baseWords, prepareAgain, preparationFailure, projectName, removeWorktree, type PreviewState, type WorkspaceOptions } from '../components/WhereItWorks'
import '../styles/launch.css'
import LaunchConfig, { requestFor } from '../components/LaunchConfig'
import { SourcePolicyPrediction } from '../components/McpSourcePolicy'
import { sourcePolicyFor } from '../lib/mcpSourcePolicy'
import { useLaunchContext, type LaunchContext } from '../components/CatalogContext'
import { allHatsDefaults, sessionDefaults } from '../api/defaults'
import { runtimeCatalog } from '../api/delegation'
import { useAccentStyle } from '../lib/theme'
import { useRegisterContext } from '../app-actions'
import { confirmStart, rememberConfigurationReview } from '../lib/start'
import { fieldsOf, flatConfig, resolveDefaults, securityKeys, securityWarnings, supports, type Picks } from '../lib/defaults'
// New session (frontend spec §7, redesign §6): a first message, a project
// and its host, the hat the project resolves to, where the session works
// (the folder, or a new worktree), the agent and its settings, then Start.
/** The security values the request composed from `context` and `picks`
 *  carries: the mode and the security axes when the catalogue is known,
 *  the agent's own defaults among them only `withAgentDefaults`; every
 *  value but the model and the protocol when it is not. */
function securityValues(context: LaunchContext, picks: Picks, withAgentDefaults: boolean): Record<string, ConfigValue> {
  const flat = flatConfig(requestFor(context, picks) ?? {}), values: Record<string, ConfigValue> = {}
  if (!context.catalog) {
    for (const [key, value] of Object.entries(flat)) if (key !== 'model' && key !== 'protocol') values[key] = value
    return values
  }
  const { sources } = resolveDefaults(context.catalog, context.defaults?.config ?? {}, picks, context.shared?.config ?? {})
  for (const key of securityKeys(context.catalog)) if (flat[key] !== undefined && (withAgentDefaults || sources[key] !== 'Agent default')) values[key] = flat[key]
  return values
}
/** The keys whose value differs between two requests, by their flat form. */
function changedKeys(shown: SessionConfig | null, fresh: SessionConfig): string[] {
  const a = flatConfig(shown ?? {}), b = flatConfig(fresh)
  return [...new Set([...Object.keys(a), ...Object.keys(b)])].filter(key => a[key] !== b[key]).sort()
}
// The footer says in one sentence what Start does.
//
// - A worktree whose preparation failed is kept (409 `workspace_prep_failed`):
//   the form shows what failed and offers to run it again, start without it
//   or remove the worktree; the message stays.
//
// - Hosts: connected ones first; offline ones listed but disabled; revoked
//   ones never offered.
// - Changing the host resets the agent, the path and the browser (in the
//   click handler, never in an effect, so a prefilled path survives the
//   prefilled host being chosen on load).
// - `/new?host=<id>&cwd=<path>` prefills both ("Start a new session in this
//   project"). A prefilled host that cannot be used is not replaced by
//   another in silence: a notice says why.
// - Start: `POST /api/sessions`, then the first prompt as its own
//   `POST …/prompt` (the server takes no first prompt with a start yet),
//   then `/sessions/<id>`. A first prompt that does not go through, or a
//   start whose delivery is unknown, still goes to the session, with a
//   notice (lib/start.ts) and the prompt kept as that session's draft.
import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from 'react'
import { ApiFailure, messageOf } from '../api/errors'
import { useClient } from '../app-client'
import { NEW_SESSION_TITLE } from '../components/NewSessionFrame'
import ProjectPicker, { type ProjectPickerHandle } from '../components/ProjectPicker'
import { useSessionScope } from '../components/SessionScope'
import { HatChip, Icon } from '../components/ui'
import type {
  ConfigValue,
  HatItem,
  HatResolution,
  HostItem,
  HostProjects,
  SessionCatalog,
  SessionConfig,
  SessionItem,
  StartSessionRequest,
  StartSessionResponse,
  WorkspacePreparationFailure,
} from '../generated/protocol'
import { agentLabel } from '../lib/agent'
import { agentOptions, agentsFor, type HostAgentChoices } from '../lib/agents'
import { saveDraft } from '../lib/drafts'
import { isLiteralPath, projectEntries } from '../lib/projects'
import { LAUNCH_DRAFT, heldLauncherDraft, type LauncherDraft } from '../lib/launcherDraft'
import { readNewSessionPrefill, sessionHref, startRefusal } from '../lib/start'
import { Link, launcherReturn, navigate, useLocation } from '../router'

/** How long the path must stay unchanged before its hat is resolved. */
export const RESOLVE_DEBOUNCE_MS = 300

/** The other agent choice: a name typed by hand. */
const OTHER = '\u0000other'

/** Hosts to offer: never a revoked one; connected first, each group in the
 *  server's order. */
export function offeredHosts(hosts: HostItem[]): HostItem[] {
  const live = hosts.filter((h) => h.revoked_at == null)
  return [...live.filter((h) => h.connected), ...live.filter((h) => !h.connected)]
}

type Resolved =
  | { state: 'idle' }
  | { state: 'pending' }
  | { state: 'ok'; resolution: HatResolution; hostId: string; path: string }
  | { state: 'failed'; error: string; hostId: string; path: string }

export default function NewSession() {
  const client = useClient()
  const browseHat = useSessionScope()?.hat ?? ''
  const { search } = useLocation()
  // Read once: the form owns its fields after that.
  const [draft] = useState(() => { const saved = readLauncherDraft(), requested = readNewSessionPrefill(search); return requested.host && (requested.host !== saved?.host || requested.cwd !== saved?.cwd) ? null : saved })
  const [prefill] = useState(() => { const requested = readNewSessionPrefill(search); return requested.host ? requested : { host: draft?.host, cwd: draft?.cwd, agent: undefined } })
  const ids = { host: useId(), agent: useId(), project: useId(), prompt: useId() }

  const [hosts, setHosts] = useState<HostItem[] | null>(null)
  const [hostsError, setHostsError] = useState<string | null>(null)
  const [hostId, setHostId] = useState('')
  const [notice, setNotice] = useState<string | null>(null)

  const [choices, setChoices] = useState<HostAgentChoices | null>(null)
  const [agent, setAgent] = useState(draft?.agent ?? '')
  const [otherName, setOtherName] = useState(draft?.otherName ?? '')

  const [projects, setProjects] = useState<HostProjects | null>(null)
  const [projectsError, setProjectsError] = useState<string | null>(null)
  /** The canonical path whose hat the recents are asked for, once it
   *  differs from the one they came for. */
  const [recentsFor, setRecentsFor] = useState<string | null>(null)
  const [cwd, setCwd] = useState('')
  const [workspace, setWorkspace] = useState<WorkspaceOptions | null>(() => {
    try { return localStorage.getItem('hennery.new-session-worktree') === 'true' ? { base: 'HEAD', files: [] } : null } catch { return null }
  })
  const [previewState, setPreviewState] = useState<PreviewState>({ preview: null, choice: 'HEAD', revision: 'HEAD', profileRead: true })
  /** A worktree whose preparation failed, kept for what comes next. */
  const [kept, setKept] = useState<WorkspacePreparationFailure | null>(null)
  const [keptBusy, setKeptBusy] = useState(false)
  /** Sessions working in the chosen folder now. */
  const [others, setOthers] = useState(0)
  const [initialText, setInitialText] = useState('')

  const [hats, setHats] = useState<HatItem[]>([])
  const [resolved, setResolved] = useState<Resolved>({ state: 'idle' })

  const [prompt, setPrompt] = useState(draft?.prompt ?? '')
  // The message as it is when a start sends it: a start that waited (a
  // preparation run again) must not send what the field said when it began.
  const promptRef = useRef(prompt)
  promptRef.current = prompt
  const [picks, setPicks] = useState<Picks>(draft?.picks ?? {})
  const [expanded, setExpanded] = useState(false)
  const [busy, setBusy] = useState(false)
  const busyRef = useRef(false), liveRef = useRef(true)
  const [draftOwner] = useState(() => crypto.randomUUID())
  const [sameLogin] = useState(() => launcherLogin(() => liveRef.current))
  useEffect(() => { liveRef.current = true; return () => { liveRef.current = false } }, [])
  const [error, setError] = useState<string | null>(null)
  const [recovery, setRecovery] = useState<{ context: string; sessionId: string; choices: { key: string; label: string }[] } | null>(null)
  const picker = useRef<ProjectPickerHandle>(null)
  const [browsePath, setBrowsePath] = useState<string | null>(null)
  /** A start from the folder browser, waiting for the folder to resolve:
   *  with the hat and the security values (the mode and the security
   *  axes) shown when Start was pressed. `full` when the catalogue was
   *  known then, so the agent's own defaults were among them; else the
   *  saved values alone were shown, and only they are compared. */
  type PendingStart = { hostId: string; path: string; agent: string; shown: { hat: string; security: Record<string, ConfigValue>; full: boolean } }
  const [pendingStart, setPendingStart] = useState<PendingStart | null>(null)
  const pendingStartRef = useRef<PendingStart | null>(null)
  const [startHeight, setStartHeight] = useState<number>()
  const [startCancelled, setStartCancelled] = useState(false)
  function clearPendingStart() { pendingStartRef.current = null; setPendingStart(null); setStartHeight(undefined) }
  function cancelPendingStart() {
    if (pendingStartRef.current === null) return
    clearPendingStart()
    setStartCancelled(true)
  }
  useEffect(() => {
    if (!pendingStart) return
    const cancel = (event: Event) => {
      const submit = event.target instanceof Element ? event.target.closest('button[type="submit"],input[type="submit"]') : null
      if (submit?.closest('form') === form.current && (event.type === 'pointerdown' || event.type === 'click' || (event instanceof KeyboardEvent && ['Enter', ' '].includes(event.key)))) return
      if (event instanceof KeyboardEvent) {
        if (event.repeat || ['Control', 'Meta', 'Shift', 'Alt', 'AltGraph'].includes(event.key)) return
        if (event.key === 'Enter' && (event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey) return
      }
      cancelPendingStart()
    }
    // Include controls outside the form, especially the dialog's close button.
    const events = ['pointerdown', 'keydown', 'input', 'click'] as const
    for (const event of events) document.addEventListener(event, cancel, true)
    // A held pixel height must not outgrow the frame after rotation or resize.
    const releaseHeight = () => setStartHeight(undefined)
    window.addEventListener('resize', releaseHeight)
    return () => {
      for (const event of events) document.removeEventListener(event, cancel, true)
      window.removeEventListener('resize', releaseHeight)
    }
  }, [pendingStart])

  // The hosts, once, and the prefilled (or first connected) host.
  useEffect(() => {
    let live = true
    client.request<HostItem[]>('GET', '/api/hosts').then(
      (all) => {
        if (!live) return
        const offered = offeredHosts(all)
        setHosts(offered)
        if (prefill.host !== undefined) {
          const wanted = offered.find((h) => h.host_id === prefill.host)
          if (wanted?.connected) {
            setHostId(wanted.host_id)
            if (prefill.cwd) {
              // Only a path is taken as one: other text is a search, no
              // path until a project is picked (as typed).
              if (isLiteralPath(prefill.cwd)) setCwd(prefill.cwd)
              setInitialText(prefill.cwd)
            }
            return
          }
          setNotice(
            wanted
              ? `${wanted.name} is offline, so the session cannot start there: pick another host.`
              : 'The host this link names is not paired any more: pick another host.',
          )
          return
        }
        const first = offered.find((h) => h.connected)
        if (first) setHostId(first.host_id)
      },
      (err) => live && setHostsError(messageOf(err)),
    )
    return () => {
      live = false
    }
  }, [client, prefill])

  // The hats, for names.
  useEffect(() => {
    let live = true
    client.request<HatItem[]>('GET', '/api/hats').then(
      (all) => live && setHats(all),
      () => {
        // Without names the preview shows the hat's id.
      },
    )
    return () => {
      live = false
    }
  }, [client])
  const hatName = (id: string) => hats.find((h) => h.id === id)?.name ?? id

  // The host's agents, the first usable one picked. A host change resets
  // the agent first (`chooseHost`), so no pick of another host is kept.
  useEffect(() => {
    if (!hostId) return
    let live = true
    setChoices(null)
    agentsFor(client, hostId).then(
      (got) => {
        if (!live) return
        const ids = Object.keys(hosts?.find(h => h.host_id === hostId)?.mcp_delivery ?? {})
        const actual = { ...got, agents: ids.map(id => got.agents.find(a => a.agent === id) ?? { agent: id, available: true, auth: 'unknown' as const, cli: 'given' as const }) }
        setChoices(actual)
        const usable = agentOptions(actual.agents).filter((o) => o.disabled === undefined)
        const wanted = prefill.agent && usable.some(o => o.agent === prefill.agent) ? prefill.agent : null
        setAgent(current => wanted ?? (usable.some(o => o.agent === current) || (current === OTHER && got.other) ? current : (usable[0]?.agent ?? (got.other ? OTHER : ''))))
      },
      (err) => live && setError(messageOf(err)),
    )
    return () => {
      live = false
    }
  }, [client, hostId, hosts, prefill.agent])

  // The host's projects: the recents of the hat the chosen path resolves to
  // (the browse hat, or host default for All hats, until one is resolved),
  // and its repositories.
  useEffect(() => {
    if (!hostId) return
    let live = true
    setProjectsError(null)
    const path = `/api/hosts/${encodeURIComponent(hostId)}/projects`
    const selector = recentsFor !== null ? `?path=${encodeURIComponent(recentsFor)}` : browseHat ? `?hat=${encodeURIComponent(browseHat)}` : ''
    client
      .request<HostProjects>('GET', path + selector)
      .then(
        (got) => live && setProjects(got),
        (err) => live && setProjectsError(messageOf(err)),
      )
    return () => {
      live = false
    }
  }, [client, hostId, recentsFor, browseHat])

  // The hat the path resolves to, once the path has rested a moment. An
  // answer for a path or host no longer chosen is dropped.
  useEffect(() => {
    if (!hostId || cwd.trim() === '') {
      setResolved({ state: 'idle' })
      return
    }
    let live = true
    const abort = new AbortController()
    setResolved({ state: 'pending' })
    const timer = setTimeout(() => {
      client
        .request<HatResolution>('POST', '/api/hats/resolve', { host_id: hostId, path: cwd.trim() }, { signal: abort.signal })
        .then(
          (resolution) => live && setResolved({ state: 'ok', resolution, hostId, path: cwd }),
          (err) => live && setResolved({ state: 'failed', error: startRefusal(err), hostId, path: cwd }),
        )
    }, RESOLVE_DEBOUNCE_MS)
    return () => {
      live = false
      clearTimeout(timer)
      abort.abort()
    }
  }, [client, hostId, cwd])

  // Recents for the resolved hat, when the list holds another hat's.
  useEffect(() => {
    if (cwd.trim() === '') { setRecentsFor(null); return }
    if (resolved.state !== 'ok' || resolved.hostId !== hostId || resolved.path !== cwd || !projects) return
    if (resolved.resolution.hat_id !== projects.recents_hat_id) setRecentsFor(resolved.resolution.canonical)
  }, [resolved, projects, cwd, hostId])

  const entries = useMemo(() => (projects ? projectEntries(projects) : []), [projects])
  const host = hosts?.find((h) => h.host_id === hostId)
  const resolvedPath = resolved.state === 'ok' && resolved.hostId === hostId && resolved.path === cwd ? resolved.resolution.canonical : null
  useEffect(() => {
    setOthers(0)
    if (!resolvedPath) return
    let live = true
    client.request<SessionItem[] | { sessions?: SessionItem[]; items?: SessionItem[] }>('GET', '/api/sessions?lifecycle=active').then(
      (page) => {
        const sessions = Array.isArray(page) ? page : page?.sessions ?? page?.items ?? []
        if (live) setOthers(sessions.filter((s) => s.host_id === hostId && s.cwd === resolvedPath && s.lifecycle === 'active').length)
      },
      () => { /* The count is a courtesy. */ },
    )
    return () => { live = false }
  }, [client, hostId, resolvedPath])
  const browseRoot = projects?.home ?? host?.workspace_roots[0]

  function chooseHost(id: string) {
    if (id === hostId) return
    setHostId(id)
    // A path, an agent and a listing of one host mean nothing on another.
    setAgent('')
    setOtherName('')
    setCwd('')
    setInitialText('')
    setProjects(null)
    setRecentsFor(null)
    setNotice('Host changed. Choose the agent and project again; their previous choices were reset.')
    setPicks({})
    setError(null)
  }

  const agentName = agent === OTHER ? otherName.trim() : agent
  const current = resolved.state === 'ok' && resolved.hostId === hostId && resolved.path === cwd ? resolved.resolution : null
  const context = useLaunchContext(hostId, agentName, current?.canonical ?? '', current?.hat_id ?? '', 0, host?.name)
  const config = requestFor(context, picks)
  const accent = useAccentStyle(hats.find(h => h.id === current?.hat_id)?.colour)
  useRegisterContext({ hostId, cwd: current?.canonical, hatId: current?.hat_id })
  useEffect(() => {
    if (!hostId || !sameLogin()) return
    // A form with no message yet writes over no message of another's: the
    // one held for another project stays until something is typed here. A
    // message of this form's own is written over, cleared on purpose too.
    if (prompt.trim() === '') { const held = heldLauncherDraft(); if (held && held.owner !== draftOwner) return }
    try { sessionStorage.setItem(LAUNCH_DRAFT, JSON.stringify({ owner: draftOwner, host: hostId, cwd, prompt, agent, otherName, picks })) } catch { /* Current form remains usable. */ }
  }, [hostId, cwd, prompt, agent, otherName, picks, draftOwner, sameLogin])
  function chooseAgent(next: string) { if (next !== agent) { setAgent(next); setPicks({}); setNotice('Agent changed. Session setting choices were reset.') } }
  // While a start or "Run it again" runs, the whole form is locked: the start
  // goes with the agent, host, project, message and ways as they were chosen.
  const locked = busy || keptBusy
  const ready = !busy && !keptBusy && host?.connected === true && agentName !== '' && current?.exists === true && current.is_dir
  // Nothing starts before both saved values were read: what the settings
  // show is what the start composes.
  const canStart = ready && kept === null && context.read && (workspace === null || (COMMIT.test(workspace.base) && previewState.profileRead))
  const readError = context.defaultsError ?? context.sharedError ?? null
  const canRequestStart = canStart || pendingStart !== null || (!busy && kept === null && host?.connected === true && agentName !== '' && browsePath !== null)
  const form = useRef<HTMLFormElement>(null)
  function retainClosedStart(sessionId: string) {
    if (!sameLogin()) return
    keepDraft(sessionId, promptRef.current)
    clearLauncherDraft(draftOwner)
  }
  function openSession(href: string) { if (sameLogin() && liveRef.current) navigate(href) }

  function start(e: FormEvent<HTMLFormElement>) {
    e.preventDefault()
    if (busyRef.current || pendingStartRef.current !== null || !sameLogin()) return
    setStartCancelled(false)
    if (picker.current?.isBrowsing()) {
      const height = e.currentTarget.getBoundingClientRect().height
      const path = picker.current.chooseShownDirectory()
      if (path === null || host?.connected !== true || !agentName) return
      const pending: PendingStart = { hostId, path, agent: agentName, shown: { hat: current?.hat_id ?? '', security: securityValues(context, picks, context.catalog !== null), full: context.catalog !== null } }
      setStartHeight(height)
      pendingStartRef.current = pending
      setPendingStart(pending)
      e.currentTarget.querySelector<HTMLButtonElement>('button[type="submit"]')?.focus()
      return
    }
    void launch(e.currentTarget)
  }

  async function launch(form: HTMLFormElement, launchPicks = picks, existing?: string) {
    if ((existing ? !ready : !canStart) || busyRef.current || !sameLogin()) return
    const config = requestFor(context, launchPicks)
    if (config === null) { setError('Choose an available session setting before starting.'); return }
    busyRef.current = true
    setBusy(true)
    setExpanded(false)
    form.closest<HTMLElement>('[role="dialog"]')?.focus()
    setError(null)
    setRecovery(null)
    let launchConfig = config
    let sessionId: string
    try {
      // The start reads both saved values fresh: a start goes with the
      // settings shown, so when the fresh values compose something else, the
      // new settings are shown instead and the start waits for another Start.
      const [defaults, shared] = await Promise.all([
        sessionDefaults(client, current!.hat_id, agentName).catch(err => { throw new Error(`The hat's values could not be read: ${messageOf(err)}`) }),
        allHatsDefaults(client, agentName).catch(err => { throw new Error(`The values for all hats could not be read: ${messageOf(err)}`) }),
      ])
      const requested = requestFor({ ...context, defaults, shared }, launchPicks)
      if (requested === null) throw new Error('Choose an available session setting before starting.')
      const changed = changedKeys(config, requested)
      if (changed.length) {
        context.adopt?.(defaults, shared)
        throw new Error(`The saved values changed since they were shown: ${changed.map(key => fieldsOf(context.catalog).find(field => field.key === key)?.option.name ?? key).join(', ')}. Check them and start again.`)
      }
      launchConfig = requested
      if (!sameLogin()) return
      // The kept worktree goes with this start; till here it stays kept, so
      // a start held back (values changed, a read failed) can use it next.
      if (existing) setKept(null)
      try { localStorage.setItem('hennery.new-session-worktree', String(workspace !== null)) } catch { /* optional preference */ }
      const request: StartSessionRequest = { host_id: hostId, agent: agentName, cwd: current!.canonical, ...launchConfig }
      const where = existing ? { workspace: { existing } } : workspace ? { workspace } : {}
      sessionId = (await client.request<StartSessionResponse>('POST', '/api/sessions', { ...request, ...where })).session_id
    } catch (err) {
      if (!sameLogin()) return
      const failure = preparationFailure(err)
      if (failure) {
        // The worktree is kept: the message stays, and the form says what to do with it.
        busyRef.current = false
        setBusy(false)
        setKept(failure)
        return
      }
      if (err instanceof ApiFailure && err.code === 'delivery_unknown' && err.sessionId) {
        clearLauncherDraft(draftOwner)
        openSession(sessionHref(err.sessionId, { kind: 'start_unknown', kept: keepDraft(err.sessionId, promptRef.current) }))
        return
      }
      if (!liveRef.current) return
      busyRef.current = false
      setBusy(false)
      setError(startRefusal(err))
      return
    }
    if (!sameLogin()) return
    if (!liveRef.current) { retainClosedStart(sessionId); return }
    // A start acknowledgement alone cannot authorize the first prompt.
    {
      // A default start has no requested configuration to verify; still check
      // the actual hat and successful attachment before releasing its prompt.
      const verifyConfig = context.catalog !== null || Object.keys(flatConfig(launchConfig)).length > 0
      let actual: SessionCatalog | null = null
      const confirmation = await confirmStart(client, sessionId, current!.hat_id, launchConfig, 30_000, verifyConfig, catalog => { actual = catalog })
      if (!sameLogin()) return
      if (!liveRef.current) { retainClosedStart(sessionId); return }
      if (confirmation !== 'confirmed') {
        const code = !verifyConfig && confirmation === 'config_unconfirmed' ? 'start_unconfirmed' : confirmation
        keepDraft(sessionId, promptRef.current)
        if (code === 'config_unconfirmed') {
          // A failed attachment may still have published its real catalog.
          actual ??= await client.request<SessionCatalog>('GET', `/api/sessions/${encodeURIComponent(sessionId)}/catalog`, undefined, { timeoutMs: 3000 }).catch(() => null)
          if (!sameLogin()) return
          if (!liveRef.current) { retainClosedStart(sessionId); return }
          const review = rememberConfigurationReview(sessionId, context.catalog, launchConfig, actual)
          if (!context.catalog) {
            // This GET reads the real start's write-through; it never probes.
            // Profile security axes remain strict even when its baseline is unknown.
            const observed = await runtimeCatalog(client, hostId, agentName, current!.canonical).catch(() => null)
            if (!sameLogin()) return
            if (!liveRef.current) { retainClosedStart(sessionId); return }
            const security = observed ? securityKeys(observed) : new Set(['mode'])
            const fields = new Map(fieldsOf(actual).map(field => [field.key, field.option]))
            const values = flatConfig(actual ?? {})
            const choices = Object.entries(flatConfig(launchConfig)).filter(([key, value]) => {
              if (key === 'protocol' || security.has(key)) return false
              const option = fields.get(key)
              return !option || !supports(option, value) || values[key] !== value || option.current !== value
            }).map(([key]) => ({ key, label: fields.get(key)?.name ?? key }))
            if (choices.length) {
              setRecovery({ context: context.key, sessionId, choices })
              setError(review ?? 'The requested session settings could not be confirmed. The first prompt was kept as a draft.')
              busyRef.current = false
              setBusy(false)
              return
            }
          }
        }
        clearLauncherDraft(draftOwner)
        openSession(sessionHref(sessionId, { kind: 'prompt_failed', code }))
        return
      }
    }
    clearLauncherDraft(draftOwner)
    // Images are not part of the first prompt yet: the composer's image
    // rules (Task 6) take them once it is shared with this form.
    const text = promptRef.current
    if (text.trim() !== '') {
      try {
        await client.request('POST', `/api/sessions/${encodeURIComponent(sessionId)}/prompt`, {
          content: [{ type: 'text', text }],
        })
      } catch (err) {
        if (!sameLogin()) return
        keepDraft(sessionId, text)
        const code = err instanceof ApiFailure ? err.code : 'unknown'
        openSession(sessionHref(sessionId, { kind: 'prompt_failed', code }))
        return
      }
    }
    openSession(sessionHref(sessionId))
  }

  async function retryPreparation() {
    if (!kept || !form.current) return
    setKeptBusy(true)
    try {
      const again = await prepareAgain(client, kept, workspace)
      if (!liveRef.current) return
      if (again) { setKept(again); return }
      await launch(form.current, picks, kept.workspace_id)
    } catch (err) {
      if (liveRef.current) setError(startRefusal(err))
    } finally { if (liveRef.current) setKeptBusy(false) }
  }
  async function startWithoutPreparation() {
    if (!kept || !form.current) return
    await launch(form.current, picks, kept.workspace_id)
  }
  // Asked and confirmed in the panel; a refusal shows there.
  async function removeKept() {
    if (!kept) return
    await removeWorktree(client, kept)
    if (liveRef.current) setKept(null)
  }

  function retryWithDefault(key: string) {
    if (!form.current || recovery?.context !== context.key) return
    const next = { ...picks, [key]: null }
    setPicks(next)
    void launch(form.current, next)
  }

  useEffect(() => {
    if (!pendingStart || pendingStartRef.current !== pendingStart) return
    if (hostId !== pendingStart.hostId || cwd !== pendingStart.path || agentName !== pendingStart.agent || host?.connected !== true) {
      cancelPendingStart()
      return
    }
    if ((resolved.state === 'failed' && resolved.hostId === hostId && resolved.path === cwd) || (current && (!current.exists || !current.is_dir || ((context.state === 'unavailable' || context.state === 'ready') && config === null)))) {
      cancelPendingStart()
      return
    }
    // The folder and its hat are settled only now: the start goes only with
    // the hat and the security values that were shown when Start was
    // pressed. Decided once the folder's catalogue is known (or known to be
    // unavailable); otherwise the settings open as they are now, and the
    // start waits for another Start.
    if (canStart && form.current && current && context.state !== 'loading') {
      clearPendingStart()
      const { shown } = pendingStart
      const now = securityValues(context, picks, shown.full)
      const keys = new Set([...Object.keys(shown.security), ...Object.keys(now)])
      // Pressed before the catalogue was known, the agent's own defaults were
      // not shown either: the start stops when they take the agent outside
      // its permission baseline, or when that baseline is not known.
      const unseen = !shown.full && context.catalog && config ? (!context.catalog.security.known ? 'The agent’s permission baseline for this folder is not known: check the settings and start again.' : securityWarnings(context.catalog, config).length ? 'The settings for this folder give the agent more permission than was shown: check them and start again.' : null) : null
      const held = shown.hat === '' ? 'No hat was shown when Start was pressed: check the settings and start again.'
        : current.hat_id !== shown.hat ? 'The folder is under another hat than was shown: check the settings and start again.'
        : [...keys].some(key => now[key] !== shown.security[key]) ? 'The session settings for this folder differ from those shown: check them and start again.'
        : unseen
      if (held !== null) { setError(held); setExpanded(true); return }
      void launch(form.current)
    }
  })

  const options = choices ? agentOptions(choices.agents) : []
  const agentWord = agentName ? (agent === OTHER ? agentName : agentLabel(agentName)) : 'The agent'
  const project = projectName(current?.canonical)
  const mono = (text: string) => <span className="t-mono"><bdi>{text}</bdi></span>
  const sentence = kept ? 'The worktree is kept for a day, or until you start or remove it.'
    : hostsError !== null ? null
    : hosts !== null && hosts.length === 0 ? 'Pair a host to start.'
    : !host ? 'Pick a host to start.'
    : !current ? 'Choose a project to start.'
    : !current.exists || !current.is_dir ? 'Choose a folder that exists on the host.'
    : workspace ? <>{agentWord} starts in a <b>new worktree</b> of <bdi>{project}</bdi> on <bdi>{host.name}</bdi>, {baseWords(previewState.choice, previewState.preview, previewState.revision, undefined, previewState.branch)}.</>
    : <>{agentWord} starts in <b><bdi>{project}</bdi></b> on <bdi>{host.name}</bdi>{previewState.branch && <>, on {mono(previewState.branch)}</>}{others > 0 && <>, next to {others === 1 ? '1 other session' : `${others} other sessions`}</>}.</>

  return (
    <form ref={form} className="ns-form hn-accent-scope" style={{ ...accent, minHeight: startHeight }} data-start-pending={pendingStart !== null ? '' : undefined} onSubmit={start} aria-busy={busy} aria-label="New session" aria-labelledby={NEW_SESSION_TITLE} onChangeCapture={cancelPendingStart} onKeyDown={e => { if (!e.defaultPrevented && !e.repeat && !e.altKey && !e.shiftKey && (e.metaKey || e.ctrlKey) && e.key === 'Enter' && !e.nativeEvent.isComposing && e.keyCode !== 229) { e.preventDefault(); if (canRequestStart) e.currentTarget.requestSubmit() } }}>
      <div className="ns-body">
        <fieldset className="ns-fields" aria-label="Session details" disabled={locked} inert={locked}>
          {kept && <PrepFailed failure={kept} busy={locked} onRetry={() => void retryPreparation()} onSkip={() => void startWithoutPreparation()} onRemove={removeKept} />}
          {notice !== null && (
            <p className="ns-note" role="status">
              <Icon name="information-circle" size={16} /><bdi>{notice}</bdi>
            </p>
          )}
          <div className="ns-ask">
            <textarea
              disabled={locked}
              id={ids.prompt}
              aria-label="First message, optional"
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={`What should ${agentName && agent !== OTHER ? agentLabel(agentName) : 'the agent'} do? You can also write this later.`}
            />
          </div>

          <section className="ns">
            <div className="ns-h"><h3 id={ids.project}>Project</h3></div>
            <div className="ns-row">
              {hostId !== '' ? (
                <div className="ns-sel ns-project">
                  <ProjectPicker
                    ref={picker}
                    onBrowsePath={setBrowsePath}
                    key={hostId}
                    hostId={hostId}
                    entries={entries}
                    browseRoot={browseRoot}
                    initialText={initialText}
                    onChange={setCwd}
                    labelledBy={ids.project}
                    recentHat={projects?.recents.length ? hatName(projects.recents_hat_id) : undefined}
                  />
                </div>
              ) : (
                <div className="ns-sel ns-project ns-project-empty" aria-labelledby={ids.project}><Icon name="folder" size={16} /><span><strong>{hosts === null && hostsError === null ? 'Loading…' : 'Pick a host first'}</strong><span>The project is one of its folders</span></span></div>
              )}
              <HostSelect hosts={hosts} hostsError={hostsError} hostId={hostId} onChoose={chooseHost} disabled={locked} />
            </div>
            {projects?.partial && <p className="ns-note"><Icon name="information-circle" size={16} /><span>The host listed only some of its repositories.</span></p>}
            {projectsError !== null && (
              <p className="ns-note ns-note-fail" role="alert">
                <Icon name="exclamation-circle" size={16} /><span>Projects could not be listed: <bdi>{projectsError}</bdi> You can still type a path.</span>
              </p>
            )}
            <HatNote resolved={resolved} hats={hats} />
            {current && <SourcePolicyPrediction policy={sourcePolicyFor(hats.find(h => h.id === current.hat_id), agentName).policy} host={host} agent={agentName} />}
          </section>

          {hostId !== '' && (
            <WhereItWorks source={{ host_id: hostId, cwd: current?.canonical }} value={workspace} onChange={setWorkspace} others={others} project={project} disabled={locked || kept !== null} onPreview={setPreviewState} />
          )}

          {hostId !== '' && (
            <section className="ns ns-agent">
              <div className="ns-h"><h3 id={ids.agent}>Agent</h3></div>
              <div className="ns-row ns-agent-row">
                {choices === null ? (
                  <p className="ns-note" role="status"><Icon name="clock" size={16} /><span>Loading…</span></p>
                ) : (
                  <div className="ui-seg" role="radiogroup" aria-labelledby={ids.agent}>
                    {options.map((o) => (
                      <label key={o.agent} className={agent === o.agent ? 'on' : undefined} title={o.disabled}>
                        <input type="radio" name={ids.agent} value={o.agent} checked={agent === o.agent} disabled={o.disabled !== undefined} onChange={() => chooseAgent(o.agent)} />
                        <bdi>{o.label}</bdi>{o.disabled !== undefined && <span className="sr-only"> <bdi>{o.disabled}</bdi></span>}
                      </label>
                    ))}
                    {choices.other && (
                      <label className={agent === OTHER ? 'on' : undefined}>
                        <input type="radio" name={ids.agent} value={OTHER} checked={agent === OTHER} onChange={() => chooseAgent(OTHER)} />
                        Other…
                      </label>
                    )}
                  </div>
                )}
                {agent === OTHER && (
                  <input
                    aria-label="Agent name"
                    className="text-input agent-name-input"
                    value={otherName}
                    onChange={(e) => setOtherName(e.target.value)}
                    placeholder="The agent's name on the host"
                    spellCheck={false}
                  />
                )}
                {current && <LaunchConfig context={context} picks={picks} onPicks={setPicks} expanded={expanded} onExpanded={setExpanded} />}
                {current && <Link className="btn btn-ghost btn-sm launch-edit-defaults" inert={locked} aria-disabled={locked} tabIndex={locked ? -1 : undefined} onClick={event => { if (locked) event.preventDefault() }} to={`/settings/agents/${encodeURIComponent(agentName)}?${new URLSearchParams({ hat: current.hat_id, return: 'new' })}`}>Edit defaults</Link>}
              </div>
              {choices !== null && options.length === 0 && !choices.other && <p className="ns-note" role="status"><Icon name="information-circle" size={16} /><span>This host offers no agent.</span></p>}
            </section>
          )}
        </fieldset>
        {recovery?.context === context.key && <div className="config-recovery">
          {error !== null && <p className="form-error" role="alert"><bdi>{error}</bdi></p>}
          <p>The first prompt was kept as a draft. <Link to={sessionHref(recovery.sessionId)}>Review started session</Link></p>
          {recovery.choices.map(choice => <button key={choice.key} type="button" className="btn btn-secondary" disabled={!canStart} onClick={() => retryWithDefault(choice.key)}>Start with agent default for {choice.label}</button>)}
        </div>}
      </div>
      <footer className="ns-foot">
        {pendingStart !== null ? <p role="status">Preparing session…</p> : <p><span>{sentence}</span></p>}
        {error !== null && recovery?.context !== context.key && (
          <p className="form-error" role="alert">
            <bdi>{error}</bdi>
          </p>
        )}
        {readError !== null && !busy && <p className="form-error" role="alert"><bdi>{readError}</bdi> {context.readAgain && <button type="button" className="btn btn-ghost btn-sm" onClick={context.readAgain}>Try again</button>}</p>}
        {startCancelled && <p className="hint" role="status">Start cancelled. Review your choices, then start again.</p>}
        <div>
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => navigate(launcherReturn(), { replace: true })}>Cancel</button>
          <button type="submit" className="btn btn-primary" aria-busy={busy || pendingStart !== null} aria-label={busy ? 'Starting…' : 'Start session'} disabled={!canRequestStart}>
            {busy ? 'Starting…' : 'Start session'}<kbd aria-hidden="true">⌘↵</kbd>
          </button>
        </div>
      </footer>
    </form>
  )
}

/** The host a session runs on: a selector with the paired hosts, connected
 *  ones first and offline ones named but not choosable. */
function HostSelect({ hosts, hostsError, hostId, onChoose, disabled }: { hosts: HostItem[] | null; hostsError: string | null; hostId: string; onChoose: (id: string) => void; disabled?: boolean }) {
  const [open, setOpen] = useState(false)
  const wrap = useRef<HTMLDivElement>(null)
  const listId = useId()
  useEffect(() => {
    if (!open) return
    const outside = (event: PointerEvent) => { if (!(event.target instanceof Node) || !wrap.current?.contains(event.target)) setOpen(false) }
    document.addEventListener('pointerdown', outside)
    return () => document.removeEventListener('pointerdown', outside)
  }, [open])
  const host = hosts?.find((h) => h.host_id === hostId)
  const empty = hosts !== null && hosts.length === 0
  const choose = (h: HostItem) => { if (!h.connected) return; onChoose(h.host_id); setOpen(false); wrap.current?.querySelector<HTMLButtonElement>('button')?.focus() }
  return (
    <div className="ns-host-wrap" ref={wrap} onKeyDown={event => { if (event.key === 'Escape' && open) { event.preventDefault(); event.stopPropagation(); setOpen(false); wrap.current?.querySelector<HTMLButtonElement>('button')?.focus() } }}>
      <button type="button" className="ns-sel ns-host" aria-haspopup="listbox" aria-expanded={open} aria-controls={open ? listId : undefined} disabled={disabled || hosts === null || empty} onClick={() => setOpen((o) => !o)}>
        <i className={'led' + (host?.connected ? '' : ' led-off')} aria-hidden="true" />
        <span>
          <strong><bdi>{host?.name ?? (hostsError !== null ? 'No host' : hosts === null ? 'Loading…' : empty ? 'No host paired' : 'Pick a host')}</bdi></strong>
          <span>Host</span>
        </span>
        <Icon name="chevron-down" size={16} />
      </button>
      {hostsError !== null && <p className="ns-note ns-note-fail" role="alert"><Icon name="exclamation-circle" size={16} /><bdi>{hostsError}</bdi></p>}
      {empty && <p className="ns-note"><Icon name="information-circle" size={16} /><span>No host is paired yet. <Link to="/settings/hosts">Pair one</Link>.</span></p>}
      {open && hosts && (
        <ul className="ppop ns-host-list" id={listId} role="listbox" aria-label="Host">
          {hosts.map((h) => (
            <li key={h.host_id} role="option" aria-selected={h.host_id === hostId} aria-disabled={!h.connected || undefined} tabIndex={0} title={h.connected ? h.name : `${h.name} · Offline`} onClick={() => choose(h)} onKeyDown={event => { if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); choose(h) } }}>
              <i className={'led' + (h.connected ? '' : ' led-off')} aria-hidden="true" />
              <span><strong><bdi>{h.name}</bdi></strong>{!h.connected && <span>Offline</span>}</span>
              {h.host_id === hostId && <Icon name="check" size={16} />}
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

/** The hat the project resolves to, as a line under it. */
function HatNote({ resolved, hats }: { resolved: Resolved; hats: HatItem[] }) {
  if (resolved.state === 'idle') return null
  if (resolved.state === 'pending') {
    return <p className="ns-note" role="status"><Icon name="clock" size={16} /><span>Finding the hat…</span></p>
  }
  if (resolved.state === 'failed') {
    return <p className="ns-note ns-note-fail" role="alert"><Icon name="exclamation-circle" size={16} /><bdi>{resolved.error}</bdi></p>
  }
  const { resolution } = resolved
  const hat = hats.find((h) => h.id === resolution.hat_id)
  return (
    <p className="ns-note" role="status">
      <HatChip colour={hat?.colour}><bdi>{hat?.name ?? resolution.hat_id}</bdi></HatChip>
      <span>{!resolution.exists ? <>This directory does not exist yet: <span className="t-mono"><bdi>{resolution.canonical}</bdi></span>.</> : !resolution.is_dir ? <>This is not a directory: <span className="t-mono"><bdi>{resolution.canonical}</bdi></span>.</> : 'The hat comes from the folder.'}</span>
    </p>
  )
}

/** A prompt that was not sent becomes the session's draft: the composer
 *  opens with it (lib/drafts.ts, the composer's own store). Whether there
 *  was one to keep; storage refused, the notice still says it was not sent. */
function keepDraft(sessionId: string, prompt: string): boolean {
  if (prompt.trim() === '') return false
  saveDraft(sessionId, prompt)
  return true
}

const LAUNCH_LOGIN = 'hennery.draft.__launcher_login__'
/** Existing logout cleanup removes this marker along with every draft.
 * Reopening a launcher shares it; signing in again creates a new lifetime.
 * No shared auth/logout helper or other screen needs a new callback. */
function launcherLogin(live: () => boolean): () => boolean {
  try {
    const token = sessionStorage.getItem(LAUNCH_LOGIN) ?? crypto.randomUUID()
    sessionStorage.setItem(LAUNCH_LOGIN, token)
    return () => { try { return sessionStorage.getItem(LAUNCH_LOGIN) === token } catch { return false } }
  } catch {
    // Storage cannot retain text either. Keep the mounted form usable,
    // while a closed launcher or auth-page navigation cannot finish it.
    return () => live() && location.pathname !== '/login' && location.pathname !== '/setup'
  }
}
function readLauncherDraft(): LauncherDraft | null {
  try {
    const value = JSON.parse(sessionStorage.getItem(LAUNCH_DRAFT) ?? 'null') as unknown
    if (!value || typeof value !== 'object') return null
    const v = value as Record<string, unknown>
    if (!['host', 'cwd', 'agent', 'otherName', 'prompt'].every(key => typeof v[key] === 'string')) return null
    if (!v.picks || typeof v.picks !== 'object' || Array.isArray(v.picks) || !Object.values(v.picks).every(p => p === null || typeof p === 'boolean' || typeof p === 'string')) return null
    return v as unknown as LauncherDraft
  } catch { return null }
}
function clearLauncherDraft(owner: string) {
  try {
    const current = JSON.parse(sessionStorage.getItem(LAUNCH_DRAFT) ?? 'null') as { owner?: unknown } | null
    if (current?.owner === owner) sessionStorage.removeItem(LAUNCH_DRAFT)
  } catch { /* Current session draft still remains. */ }
}
