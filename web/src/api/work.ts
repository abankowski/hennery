import type { Client } from './client'

export type TicketStatus = 'queued' | 'working' | 'waiting' | 'blocked' | 'paused' | 'done' | 'cancelled'
export interface Criterion {
  text: string
  evidence?: string | null
}
export interface Step {
  text: string
  done: boolean
}
export interface TicketFields {
  require_operator_access?: boolean
  title: string
  project: string
  description: string
  criteria: Criterion[]
  steps: Step[]
  priority: number
  milestone: string | null
  labels: string[]
  dependencies: string[]
  parent_id: string | null
}
export interface Ticket extends TicketFields {
  id: string
  hat_id: string
  original_request: string
  authority: string
  version: number
  dependency_blockers?: { id: string; status: TicketStatus; title: string }[]
  reviewed_version: number
  status: TicketStatus
  next_action: string
  result: string
  archived: boolean
  source: { url: string; provider: string; external_id?: string } | null
  created_at: number
  updated_at: number
  history?: { version: number; actor: string; at: number; summary: string }[]
}
export interface Attempt {
  generation: number
  session_id: string | null
  phase: string
  checkpoint: string
  next_check: number | null
  started_at: number
}
export interface OperatorInstruction {
  version: number
  at: number
  mode: 'append' | 'replace'
  text: string
}
export interface Execution {
  /** The operator's direction the next round follows: the latest replacement and later additions. */
  instructions?: OperatorInstruction[]
  previous_answer?: { version: number; answer: string } | null
  stop_verification?: { generation: number; session_id: string | null } | null
  uncertain_effect?: boolean
  reason?: string | null
  runtime_question?: { session_id: string; pending_id: string; kind: string } | null
  enabled: boolean
  question: string | null
  attempts: Attempt[]
}
export interface WorkRule {
  id: string
  version: number
  project: string
  name: string
  provider: 'github' | 'feed'
  source: string
  repositories?: string[]
  observer_host_id?: string | null
  author: string
  finish: string
  authority: string
  include_existing: boolean
  enabled: boolean
  next_check_at?: number | null
  last_attempted_at?: number | null
  coverage_through?: number | null
  coverage_gap_since?: number | null
  last_checked_at: number | null
  issue: string | null
  has_token: boolean
}
export interface Runner {
  quick_request_authority?: string | null
  revision: number
  host_id: string
  cwd: string
  agent: string
  concurrency: number
  enabled: boolean
}

export const workApi = (hat: string) => '/api/hats/' + encodeURIComponent(hat)
export const ticketsApi = (hat: string, id?: string) =>
  workApi(hat) + '/tickets' + (id ? '/' + encodeURIComponent(id) : '')
export const execApi = (hat: string, id: string) => workApi(hat) + '/work/tickets/' + encodeURIComponent(id)
export function workLink(hat: string, params: Record<string, string> = {}) {
  return '/work?' + new URLSearchParams({ hat, ...params })
}
export async function listTickets(client: Client, hat: string) {
  const tickets = new Map<string, Ticket>()
  let after = ''
  do {
    const page: { tickets: Ticket[]; next_cursor: string | null } = await client.request(
      'GET',
      ticketsApi(hat) + '?' + new URLSearchParams({ limit: '100', ...(after ? { after } : {}) })
    )
    for (const ticket of page.tickets) tickets.set(ticket.id, ticket)
    after = page.next_cursor ?? ''
  } while (after)
  return [...tickets.values()].sort(
    (a, b) => a.priority - b.priority || b.updated_at - a.updated_at || a.id.localeCompare(b.id)
  )
}

export const statusLabel: Record<TicketStatus, string> = {
  queued: 'Queued',
  working: 'In progress',
  waiting: 'Waiting',
  blocked: 'Needs you',
  paused: 'Paused',
  done: 'Completed',
  cancelled: 'Cancelled',
}
export const priorityLabels = ['Urgent', 'High', 'Normal', 'Low']
export const when = (seconds: number) => new Date(seconds * 1000).toLocaleString()
export const shortId = (id: string) => (id.length > 16 ? id.slice(-8) : id)
export function externalUrl(text: string): string | null {
  try {
    const url = new URL(text)
    return ['https:', 'http:'].includes(url.protocol) && !url.username && !url.password ? url.href : null
  } catch {
    return null
  }
}
