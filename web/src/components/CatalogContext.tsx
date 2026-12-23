import { useEffect, useMemo, useState } from 'react'
import { useClient } from '../app-client'
import { runtimeCatalog } from '../api/delegation'
import { allHatsDefaults, sessionDefaults } from '../api/defaults'
import { catalogError, messageOf } from '../api/errors'
import type { HatSessionDefaults, HostCatalog, OwnerSessionDefaults } from '../generated/protocol'
import { usableCatalog } from '../lib/defaults'

export interface LaunchContext {
  key: string
  state: 'loading' | 'ready' | 'unavailable'
  catalog: HostCatalog | null
  defaults: HatSessionDefaults | null
  /** The owner's values for all hats of the agent; `null` until read, or
   *  when the collector has none to give (the server fills them at the
   *  start anyway). */
  shared: OwnerSessionDefaults | null
  /** Why the values for all hats could not be read; nothing starts
   *  without them. */
  sharedError?: string
  /** Why the hat's own values could not be read; nothing starts without
   *  them either. */
  defaultsError?: string
  /** Both saved values were read: what the settings show is what a start
   *  composes. */
  read: boolean
  error?: string
  refresh?: () => void
  refreshing?: boolean
  /** Reads the saved values again after a failure. */
  readAgain?: () => void
  /** Takes the values a start read fresh as the ones shown. */
  adopt?: (defaults: HatSessionDefaults, shared: OwnerSessionDefaults | null) => void
}
/** Each response belongs to the whole canonical context, never the last probe. */
export function useLaunchContext(host: string, agent: string, cwd: string, hat: string, generation = 0, hostName = host): LaunchContext {
  const client = useClient(), key = JSON.stringify([host, agent, cwd, hat, generation, hostName])
  // A → B → A is a new read, even when B never finished loading.
  const request = useMemo(() => ({}), [key])
  const [result, setResult] = useState<(Omit<LaunchContext, 'defaults' | 'shared' | 'read'> & { request: object; serial: number }) | null>(null)
  // The saved values are the hat's and the agent's, whatever the directory,
  // and once read they stay known across a change of directory under the
  // same hat: a start reads them fresh anyway.
  const readKey = JSON.stringify([hat, agent])
  const [saved, setSaved] = useState<Record<string, { defaults: HatSessionDefaults | null; error?: string }>>({})
  const [shared, setShared] = useState<Record<string, { defaults: OwnerSessionDefaults | null; error?: string }>>({})
  const [refreshRequest, setRefreshRequest] = useState<{ request: object; serial: number } | null>(null)
  const [readRequest, setReadRequest] = useState<{ key: string; serial: number } | null>(null)
  const serial = refreshRequest?.request === request ? refreshRequest.serial : 0
  const reads = readRequest?.key === readKey ? readRequest.serial : 0
  const readAgain = () => setReadRequest(previous => ({ key: readKey, serial: previous?.key === readKey ? previous.serial + 1 : 1 }))
  const refresh = () => { setRefreshRequest(previous => ({ request, serial: previous?.request === request ? previous.serial + 1 : 1 })); readAgain() }
  const adopt = (defaults: HatSessionDefaults, sharedDefaults: OwnerSessionDefaults | null) => {
    setSaved(previous => ({ ...previous, [readKey]: { defaults } }))
    setShared(previous => ({ ...previous, [readKey]: { defaults: sharedDefaults } }))
  }
  const complete = !!host && !!agent && !!cwd && !!hat
  useEffect(() => {
    if (!complete) return
    const abort = new AbortController()
    let live = true
    sessionDefaults(client, hat, agent, abort.signal).then(
      defaults => { if (live) setSaved(previous => ({ ...previous, [readKey]: { defaults } })) },
      err => { if (live) setSaved(previous => ({ ...previous, [readKey]: { defaults: null, error: `The hat's values could not be read: ${messageOf(err)}` } })) },
    )
    allHatsDefaults(client, agent, abort.signal).then(
      defaults => { if (live) setShared(previous => ({ ...previous, [readKey]: { defaults } })) },
      err => { if (live) setShared(previous => ({ ...previous, [readKey]: { defaults: null, error: `The values for all hats could not be read: ${messageOf(err)}` } })) },
    )
    return () => { live = false; abort.abort() }
  }, [client, hat, agent, readKey, complete, reads])
  useEffect(() => {
    if (!host || !agent || !cwd || !hat) return
    const abort = new AbortController()
    let live = true
    runtimeCatalog(client, host, agent, cwd, abort.signal, serial > 0).then(
      catalog => { if (live) setResult({ key, request, serial, state: catalog.freshness === 'unknown' || usableCatalog(catalog) ? 'ready' : 'unavailable', catalog: usableCatalog(catalog) ? catalog : null }) },
      err => { if (live) setResult(previous => ({ key, request, serial, state: previous?.request === request && previous.catalog ? 'ready' : 'unavailable', catalog: previous?.request === request ? previous.catalog : null, error: catalogError(err, hostName, agent) })) },
    )
    return () => { live = false; abort.abort() }
  }, [client, host, hostName, agent, cwd, hat, key, request, serial])
  const own = saved[readKey] ?? null, all = shared[readKey] ?? null
  return {
    ...(result?.request === request ? result : { key, state: 'loading' as const, catalog: null }),
    defaults: own?.defaults ?? null, defaultsError: own?.error,
    shared: all?.defaults ?? null, sharedError: all?.error,
    read: own !== null && own.error === undefined && all !== null && all.error === undefined,
    refresh: complete ? refresh : undefined, refreshing: complete && serial > 0 && (result?.request !== request || result.serial !== serial),
    readAgain: complete ? readAgain : undefined, adopt: complete ? adopt : undefined,
  }
}
