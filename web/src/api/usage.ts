// Usage per account (redesign 2026-12 §11.8).
import type { UsageAccounts } from '../generated/protocol'
import type { Client, RequestOptions } from './client'
export function accountUsage(client: Client, options?: RequestOptions): Promise<UsageAccounts> {
  return client.request('GET', '/api/usage/accounts', undefined, options)
}
