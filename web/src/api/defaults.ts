import type { Client } from './client'
import type { HatSessionDefaults, OwnerSessionDefaults, PutHatSessionDefaults } from '../generated/protocol'
const path = (hat: string, agent: string) => `/api/hats/${encodeURIComponent(hat)}/session-defaults?${new URLSearchParams({ agent })}`
const allPath = (agent: string) => `/api/session-defaults?${new URLSearchParams({ agent })}`
export function sessionDefaults(client: Client, hat: string, agent: string, signal?: AbortSignal): Promise<HatSessionDefaults> {
  return client.request('GET', path(hat, agent), undefined, { signal })
}
export function putSessionDefaults(client: Client, hat: string, agent: string, value: PutHatSessionDefaults): Promise<HatSessionDefaults> {
  return client.request('PUT', path(hat, agent), value)
}
/** The owner's values for all hats of `agent` (redesign 2026-12 §9). */
export function allHatsDefaults(client: Client, agent: string, signal?: AbortSignal): Promise<OwnerSessionDefaults> {
  return client.request('GET', allPath(agent), undefined, { signal })
}
export function putAllHatsDefaults(client: Client, agent: string, value: PutHatSessionDefaults): Promise<OwnerSessionDefaults> {
  return client.request('PUT', allPath(agent), value)
}
