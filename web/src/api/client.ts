// The typed transport (client view spec §6, frontend spec §3): every API
// call goes through `request`, which answers the three refusals the same
// way everywhere.
//
// - 401 `unauthenticated`: to the login screen, which returns here.
// - 403 `step_up_required`: the step-up dialog, then the request once more.
//   Safe to send again: every step-up check runs before its handler does
//   anything (`require_step_up` is a route or handler layer; the handlers
//   that check for themselves check before they read or write), so the
//   refused attempt changed nothing. Never a third time, never another
//   dialog.
// - Anything else not 2xx: an `ApiFailure` with the server's code.
//
// `mode` is left at fetch's default, `cors`: with it a same-origin `POST`
// carries `Origin`, which the server requires, under the page's
// `Referrer-Policy: no-referrer`.
import type { WorkspacePreparationFailure } from '../generated/protocol'
import { ApiFailure, Unauthenticated, retryAfterSeconds } from './errors'
import { loginHref } from './next'
import { navigationGate } from '../pwa/navigation'

export interface ClientDeps {
  fetch: typeof fetch
  /** Navigate inside the app (`history.pushState`), never to another origin. */
  navigate: (to: string) => void
  /** The current path and query, without the fragment. */
  here: () => { pathname: string; search: string }
  /** Open the step-up dialog: resolves once stepped up, rejects with
   *  `StepUpCancelled` when dismissed. */
  stepUp: () => Promise<void>
}

export interface RequestOptions {
  /** `false` on the step-up routes themselves: a 403 there is an error. */
  stepUp?: boolean
  signal?: AbortSignal
  /** Each HTTP attempt gets its own deadline; human confirmation has none. */
  timeoutMs?: number
  /** Recheck operation ownership before the initial attempt and its retry. */
  beforeSend?: () => Promise<void>
  /** Same-origin response metadata, separate from the JSON wire body. */
  onResponse?: (response: Response) => void
}

/** Screens whose own 401s are answers, not a reason to go and sign in. */
const SIGN_IN_PAGES = ['/login', '/setup']

export class Client {
  private readonly deps: ClientDeps
  private steppingUp: Promise<void> | null = null

  constructor(deps: ClientDeps) {
    this.deps = deps
  }

  /** A fresh confirmation without resending a request (OAuth needs a new click). */
  async confirm(): Promise<void> {
    const finish = navigationGate.mutation()
    try { await this.stepUpOnce() } finally { finish() }
  }

  /** `method path` with a JSON body, answered as JSON (`undefined` for an
   *  empty answer). */
  async request<T>(method: string, path: string, body?: unknown, options: RequestOptions = {}): Promise<T> {
    const finish = method === 'GET' || method === 'HEAD' ? () => {} : navigationGate.mutation()
    try {
    const first = await this.networkAttempt<{ retry: true } | { retry: false; value: T }>(method, path, body, options, async (response) => {
      if (options.stepUp !== false && await isStepUpRequired(response)) return { retry: true }
      options.onResponse?.(response)
      return { retry: false, value: await this.answer<T>(response) }
    })
    if (!first.retry) return first.value
    await this.stepUpOnce()
    const value = await this.networkAttempt<T>(method, path, body, options, async (response) => {
      options.onResponse?.(response)
      return this.answer<T>(response)
    })
    return value
    } finally { finish() }
  }

  private async networkAttempt<T>(method: string, path: string, body: unknown, options: RequestOptions, read: (response: Response) => Promise<T>): Promise<T> {
    if (options.beforeSend) await options.beforeSend()
    if (options.timeoutMs === undefined) return read(await this.send(method, path, body, options.signal))
    const controller = new AbortController()
    const abort = () => controller.abort(options.signal?.reason)
    if (options.signal?.aborted) abort()
    else options.signal?.addEventListener('abort', abort, { once: true })
    const timer = setTimeout(() => controller.abort(), options.timeoutMs)
    try { return await read(await this.send(method, path, body, controller.signal)) }
    finally { clearTimeout(timer); options.signal?.removeEventListener('abort', abort) }
  }

  /** A `GET` whose answer the caller reads itself (the SSE helper): the 401
   *  rule applies; any other status is the caller's. */
  async open(path: string, headers: Record<string, string>, signal: AbortSignal): Promise<Response> {
    const response = await this.deps.fetch(path, { method: 'GET', headers, credentials: 'same-origin', signal })
    if (response.status === 401) await this.unauthenticated(response)
    return response
  }

  private send(method: string, path: string, body: unknown, signal?: AbortSignal): Promise<Response> {
    const headers: Record<string, string> = { Accept: 'application/json' }
    const init: RequestInit = { method, headers, credentials: 'same-origin', signal }
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json'
      init.body = JSON.stringify(body)
    }
    return this.deps.fetch(path, init)
  }

  /** One dialog for every request refused while it is open. */
  private stepUpOnce(): Promise<void> {
    if (!this.steppingUp) {
      this.steppingUp = this.deps.stepUp().finally(() => {
        this.steppingUp = null
      })
    }
    return this.steppingUp
  }

  private async answer<T>(response: Response): Promise<T> {
    if (response.ok) {
      if (response.status === 204 || response.status === 205) return undefined as T
      const type = response.headers.get('content-type') ?? ''
      return (type.includes('application/json') ? await response.json() : await response.text()) as T
    }
    if (response.status === 401) await this.unauthenticated(response)
    // A 429 always says when; a 503 may (the index being built says 2 s).
    const after = response.headers.get('retry-after')
    const retryAfter = response.status === 429 || (response.status === 503 && after !== null) ? retryAfterSeconds(after) : undefined
    throw new ApiFailure(response.status, await errorBody(response), retryAfter)
  }

  /** A 401 `unauthenticated` sends the browser to sign in, and back here
   *  afterwards; on the sign-in screens it is only an error. */
  private async unauthenticated(response: Response): Promise<void> {
    const body = await errorBody(response.clone())
    const { pathname, search } = this.deps.here()
    if (body?.code !== 'unauthenticated' || SIGN_IN_PAGES.includes(pathname)) return
    this.deps.navigate(loginHref(pathname + search))
    throw new Unauthenticated()
  }
}

async function errorBody(
  response: Response,
): Promise<{ code?: string; message?: string; session_id?: string; workspace?: WorkspacePreparationFailure } | undefined> {
  try {
    const body: unknown = await response.json()
    if (body && typeof body === 'object') {
      const { code, message, session_id, workspace } = body as Record<string, unknown>
      return {
        code: typeof code === 'string' ? code : undefined,
        message: typeof message === 'string' ? message : undefined,
        // A start whose delivery is unknown names the session it created.
        session_id: typeof session_id === 'string' ? session_id : undefined,
        // A start refused `workspace_prep_failed` names the worktree it kept.
        workspace: keptWorkspace(workspace),
      }
    }
  } catch {
    // Not JSON: the status speaks for itself.
  }
  return undefined
}

/** The kept worktree of a refused start, if the body carries a whole one. */
function keptWorkspace(value: unknown): WorkspacePreparationFailure | undefined {
  if (!value || typeof value !== 'object') return undefined
  const w = value as Record<string, unknown>
  if (typeof w.workspace_id !== 'string' || typeof w.root !== 'string' || typeof w.branch !== 'string' || typeof w.cwd !== 'string' || typeof w.error !== 'string') return undefined
  return {
    workspace_id: w.workspace_id, root: w.root, branch: w.branch, cwd: w.cwd, error: w.error,
    command: typeof w.command === 'string' ? w.command : undefined,
    output: typeof w.output === 'string' ? w.output : undefined,
    exit_code: typeof w.exit_code === 'number' ? w.exit_code : undefined,
  }
}

async function isStepUpRequired(response: Response): Promise<boolean> {
  if (response.status !== 403) return false
  return (await errorBody(response.clone()))?.code === 'step_up_required'
}
