// What an agent's Settings page shows (redesign 2026-12 §9, `AgentAll`,
// `AgentHat`, `AgentCompare`): the rows of a hat's values, where each value
// comes from, what every host uses on its own, and what a new session gets.
// The owner's values for all hats sit on top of what the host uses, and a
// hat's own values on top of those (Host > All hats > hat > session).
import type { ConfigValue, HatItem, HatSessionDefaults, HostCatalog, HostItem, McpSourcePolicy, OwnerSessionDefaults, SessionConfig } from '../generated/protocol'
import type { Choice, ConfigOption } from './catalog'
import { agentLabel } from './agent'
import { fieldsOf, flatConfig, resolveDefaults, securityKeys, securityWarnings, supports, usableCatalog, valueLabel } from './defaults'
import { sourcePolicyFor } from './mcpSourcePolicy'
import { protocolValue } from './protocol'

/** One host as the page read it: its catalogue in the home folder, or why
 *  there is none. */
export interface HostReading {
  host: HostItem
  catalog: HostCatalog | null
  /** The read failed: the host is offline, or it answered with an error. */
  error?: string
}

/** A row of the page: a config key, its words, and the choices every
 *  readable host offers for it. */
export interface SettingRow {
  key: string
  title: string
  hint: string
  kind: 'select' | 'boolean'
  choices: Choice[]
}

export const PROTOCOL_KEY = 'protocol'
export const MCP_KEY = 'mcp'
export const PROTOCOL_CHOICES: Choice[] = [{ value: 'v1', name: 'v1' }, { value: 'v2-v1', name: 'v2, fall back to v1' }, { value: 'v2', name: 'v2 only' }]
export const MCP_CHOICES: { value: McpSourcePolicy; name: string }[] = [{ value: 'managed_only', name: 'Only from Hennery' }, { value: 'managed_plus_native', name: 'Also from the host' }, { value: 'legacy', name: 'Agent default' }]

/** The words of a key: the design's for the known ones, the adapter's for
 *  the rest. */
export function rowWords(agent: string, key: string, option?: ConfigOption): { title: string; hint: string } {
  const name = agentLabel(agent)
  if (key === 'model') return { title: 'Model', hint: 'Which model does the work.' }
  if (key === 'mode') return agent === 'codex' ? { title: 'Approval mode', hint: 'What Codex may do without asking.' } : { title: 'Permission mode', hint: `When ${name} stops to ask you.` }
  if (key === PROTOCOL_KEY) return { title: 'Protocol (ACP)', hint: 'How Hennery talks to the agent. Keep v1 unless you are testing v2.' }
  if (key === MCP_KEY) return { title: 'MCP servers', hint: 'Which tools it can reach. Servers from the host can be shared between hats.' }
  if (key === 'effort' || key === 'reasoning_effort' || option?.category === 'thought_level') return { title: option?.name ?? 'Effort', hint: 'How long it thinks. Higher is slower and uses more tokens.' }
  if (key === 'fast' || key === 'fast_mode') return { title: 'Fast mode', hint: 'Quicker answers, higher usage.' }
  return { title: option?.name ?? key, hint: option?.description ?? '' }
}

/** The readings whose catalogue can be read: online, answered, usable. */
export function readable(readings: HostReading[]): (HostReading & { catalog: HostCatalog })[] {
  return readings.filter((r): r is HostReading & { catalog: HostCatalog } => usableCatalog(r.catalog))
}

/** The rows of an agent: the model and the mode first, then every other
 *  option any readable host offers, then the protocol. A saved key no host
 *  offers keeps a row, so the value can be seen and cleared. */
export function settingRows(agent: string, readings: HostReading[], saved: Record<string, ConfigValue> = {}): SettingRow[] {
  const byKey = new Map<string, SettingRow>()
  for (const { catalog } of readable(readings)) {
    for (const { key, option } of fieldsOf(catalog)) {
      const row = byKey.get(key)
      if (!row) { byKey.set(key, { key, ...rowWords(agent, key, option), kind: option.kind, choices: option.kind === 'select' ? [...option.choices] : [] }); continue }
      if (option.kind === 'select') for (const choice of option.choices) if (!row.choices.some(c => c.value === choice.value)) row.choices.push(choice)
    }
  }
  for (const key of Object.keys(saved)) {
    if (key === PROTOCOL_KEY || byKey.has(key)) continue
    byKey.set(key, { key, ...rowWords(agent, key), kind: typeof saved[key] === 'boolean' ? 'boolean' : 'select', choices: [] })
  }
  const rows = [...byKey.values()]
  const rank = (key: string) => ['model', 'mode'].indexOf(key) + 1 || 9
  rows.sort((a, b) => rank(a.key) - rank(b.key) || (rank(a.key) < 9 ? 0 : a.key < b.key ? -1 : a.key > b.key ? 1 : 0))
  return [...rows, { key: PROTOCOL_KEY, ...rowWords(agent, PROTOCOL_KEY), kind: 'select', choices: PROTOCOL_CHOICES }]
}

/** The name of `value` in `row`: the adapter's for a choice, On/Off for a
 *  switch, the value itself otherwise. */
export function choiceName(row: Pick<SettingRow, 'key' | 'choices'>, value: ConfigValue | undefined): string {
  if (value === undefined) return ''
  if (typeof value === 'boolean') return value ? 'On' : 'Off'
  if (row.key === PROTOCOL_KEY) return PROTOCOL_CHOICES.find(c => c.value === value)?.name ?? String(value)
  return row.choices.find(c => c.value === value)?.name ?? String(value)
}

/** What a host uses for `key` on its own, when its catalogue has it. */
export function hostValue(reading: HostReading, key: string): ConfigValue | undefined {
  if (!usableCatalog(reading.catalog)) return undefined
  if (key === PROTOCOL_KEY) return 'v1'
  const value = flatConfig(reading.catalog.defaults)[key]
  const option = fieldsOf(reading.catalog).find(f => f.key === key)?.option
  return option && value !== undefined && supports(option, value) ? value : undefined
}

/** The words of a value a hat does not set: the value for all hats when
 *  there is one, else what the hosts use, when they agree, else that it
 *  differs. */
export function inheritedLabel(row: SettingRow, readings: HostReading[], shared: SessionConfig = {}): string {
  const all = flatConfig(shared)[row.key]
  if (all !== undefined) return `${choiceName(row, all)} (for all hats)`
  if (row.key === PROTOCOL_KEY) return 'v1 (the default)'
  const names = [...new Set(readable(readings).map(r => hostValue(r, row.key)).filter((v): v is ConfigValue => v !== undefined).map(v => choiceName(row, v)))]
  if (names.length === 0) return 'Same as the host'
  if (names.length === 1) return `${names[0]} (from the host)`
  return 'From the host (differs per host)'
}

/** The hosts whose catalogue has `key` but not `value`: a saved value they
 *  do not offer any more. */
export function notOfferedOn(readings: HostReading[], key: string, value: ConfigValue): HostItem[] {
  if (key === PROTOCOL_KEY) return []
  return readable(readings).filter(r => { const option = fieldsOf(r.catalog).find(f => f.key === key)?.option; return option !== undefined && !supports(option, value) }).map(r => r.host)
}

/** Whether a wrong `key` lets the agent act with fewer prompts on some host. */
export function strictKey(readings: HostReading[], key: string): boolean {
  return readable(readings).some(r => securityKeys(r.catalog).has(key))
}

/** The warnings a hat's values earn on any readable host: the mode outside
 *  the baseline in the design's words, any other security axis in the
 *  catalogue's. */
export function riskWarnings(agent: string, hatName: string, readings: HostReading[], config: SessionConfig): string[] {
  const flat = flatConfig(config), out: string[] = []
  for (const { catalog } of readable(readings)) {
    if (!catalog.security.known) continue
    for (const [key, allowed] of Object.entries(catalog.security.axes)) {
      if (!Object.hasOwn(flat, key) || allowed.includes(flat[key])) continue
      out.push(key === 'mode' ? `New ${agentLabel(agent)} sessions in ${hatName} act without asking you first.` : securityWarnings(catalog, { axes: { [key]: flat[key] } })[0] ?? `${key} is outside the agent’s permission baseline.`)
    }
  }
  return [...new Set(out)]
}

/** The number of values a hat sets itself for `agent`. */
export function ownCount(record: HatSessionDefaults | null | undefined, hat: HatItem | undefined, agent: string): number {
  return Object.keys(flatConfig(record?.config ?? {})).length + (hat?.mcp_source_overrides?.[agent]?.policy != null ? 1 : 0)
}

/** The number of values set for all hats of `agent`. */
export function allCount(record: OwnerSessionDefaults | null | undefined): number {
  return Object.keys(flatConfig(record?.config ?? {})).length
}

export interface SessionGets {
  /** By row key: what a session on this host starts with. */
  values: Record<string, ConfigValue | undefined>
  /** Saved keys the host does not offer; the agent gets the host's value
   *  (or must confirm a security value before the first prompt). */
  missing: string[]
}

/** What a new session of a hat gets on one readable host: the hat's
 *  values over the values for all hats over the host's. */
export function sessionGets(reading: HostReading & { catalog: HostCatalog }, config: SessionConfig, shared: SessionConfig = {}): SessionGets {
  const result = resolveDefaults(reading.catalog, config, {}, shared)
  const values: Record<string, ConfigValue | undefined> = { ...flatConfig(result.config) }
  if (values[PROTOCOL_KEY] === undefined) values[PROTOCOL_KEY] = 'v1'
  const combined = { ...flatConfig(shared), ...flatConfig(config) }
  const missing = Object.keys(combined).filter(key => key !== PROTOCOL_KEY && notOfferedOn([reading], key, combined[key]).length > 0)
  return { values, missing }
}

/** The MCP servers a hat's sessions of `agent` reach, and whether the hat
 *  sets it for that agent. */
export function mcpOf(hat: HatItem, agent: string): { policy: McpSourcePolicy; own: boolean } {
  return { policy: sourcePolicyFor(hat, agent).policy, own: hat.mcp_source_overrides?.[agent]?.policy != null }
}

export const mcpName = (policy: McpSourcePolicy | undefined): string => MCP_CHOICES.find(c => c.value === policy)?.name ?? 'Agent default'

/** The policies every readable host supports for `agent`. */
export function mcpSupported(readings: HostReading[], agent: string): McpSourcePolicy[] {
  return [...new Set(readings.filter(r => !r.host.revoked_at).flatMap(r => r.host.mcp_source_policies?.[agent] ?? []))]
}

/** When a host's catalogue was read, in the design's words. */
export function lastRead(reading: HostReading, now = Date.now()): string {
  const seen = reading.host.last_seen_at ? ago(Date.parse(reading.host.last_seen_at) / 1000, now) : ''
  if (!reading.host.connected) return seen ? `Offline, ${seen}` : 'Offline'
  if (reading.error) return 'Could not read'
  if (!reading.catalog || reading.catalog.freshness === 'unknown') return 'Not read yet'
  if (reading.catalog.freshness === 'fresh' && reading.catalog.saved_at === undefined) return 'Just now'
  return reading.catalog.saved_at === undefined ? 'Just now' : ago(reading.catalog.saved_at, now)
}

function ago(seconds: number, now: number): string {
  const s = Math.max(0, Math.floor(now / 1000 - seconds))
  if (s < 60) return 'just now'
  if (s < 3600) return `${Math.floor(s / 60)} min ago`
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`
  const d = Math.floor(s / 86400)
  return `${d} ${d === 1 ? 'day' : 'days'} ago`
}

/** The config a hat row's select edits: `''` is "not set here", a boolean
 *  travels as its word. */
export function selectValue(value: ConfigValue | undefined): string {
  return value === undefined ? '' : String(value)
}
export function fromSelect(row: Pick<SettingRow, 'key' | 'kind'>, raw: string): ConfigValue | undefined {
  if (raw === '') return undefined
  if (row.kind === 'boolean') return raw === 'true'
  if (row.key === PROTOCOL_KEY) return protocolValue(raw)
  return raw
}

/** `valueLabel` for a key on one reading, for tables. */
export function cellLabel(reading: HostReading, key: string, value: ConfigValue | undefined): string {
  if (value === undefined) return '—'
  if (key === PROTOCOL_KEY) return PROTOCOL_CHOICES.find(c => c.value === value)?.name ?? String(value)
  return valueLabel(reading.catalog, key, value)
}
