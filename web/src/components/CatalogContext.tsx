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
  /** Why the values for all hats could not be read; a start reads them
   *  again and does not go ahead without them. */
  sharedError?: string
  error?: string
  refresh?: () => void
  refreshing?: boolean
}
/** Each response belongs to the whole canonical context, never the last probe. */
export function useLaunchContext(host: string, agent: string, cwd: string, hat: string, generation = 0, hostName = host): LaunchContext {
  const client = useClient(), key = JSON.stringify([host, agent, cwd, hat, generation, hostName])
  // A → B → A is a new read, even when B never finished loading.
  const request = useMemo(() => ({}), [key])
  const [result, setResult] = useState<(Omit<LaunchContext, 'defaults' | 'shared'> & { request: object; serial: number }) | null>(null)
  const [saved, setSaved] = useState<{ request: object; defaults: HatSessionDefaults } | null>(null)
  const [shared, setShared] = useState<{ request: object; defaults: OwnerSessionDefaults | null; error?: string } | null>(null)
  const [refreshRequest, setRefreshRequest] = useState<{ request: object; serial: number } | null>(null)
  const serial = refreshRequest?.request === request ? refreshRequest.serial : 0
  const refresh = () => setRefreshRequest(previous => ({ request, serial: previous?.request === request ? previous.serial + 1 : 1 }))
  const complete = !!host && !!agent && !!cwd && !!hat
  useEffect(() => {
    if (!complete) return
    const abort = new AbortController()
    let live = true
    sessionDefaults(client, hat, agent, abort.signal).then(defaults => { if (live) setSaved({ request, defaults }) }, () => { /* Start retries this required read and reports any failure. */ })
    allHatsDefaults(client, agent, abort.signal).then(defaults => { if (live) setShared({ request, defaults }) }, err => { if (live) setShared({ request, defaults: null, error: `The values for all hats could not be read: ${messageOf(err)}` }) })
    return () => { live = false; abort.abort() }
  }, [client, hat, agent, request, complete])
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
  return { ...(result?.request === request ? result : { key, state: 'loading' as const, catalog: null }), defaults: saved?.request === request ? saved.defaults : null, shared: shared?.request === request ? shared.defaults : null, sharedError: shared?.request === request ? shared.error : undefined, refresh: complete ? refresh : undefined, refreshing: complete && serial > 0 && (result?.request !== request || result.serial !== serial) }
}
