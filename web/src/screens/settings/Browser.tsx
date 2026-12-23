// This browser (redesign 2026-12 §9, `SettingsBrowser`): how Hennery looks
// here (the theme, tool calls open or closed) and whether this browser gets
// notifications. Other devices keep their own settings; what a
// notification shows is set on each hat's page.
import { useCallback, useEffect, useMemo, useState } from 'react'
import { pushDevices, vapid } from '../../api/device'
import { messageOf } from '../../api/errors'
import { useClient } from '../../app-client'
import { Button } from '../../components/ui'
import type { PushSubscriptionItem } from '../../generated/protocol'
import { setAppearance, useAppearance, type Preference } from '../../lib/theme'
import { Text } from '../../lib/text'
import { setToolDisplay, useToolDisplay } from '../../lib/toolDisplay'
import { BrowserPush, classifyPush, type PushState } from '../../pwa/device'
import { pushJournal, type PushRecord } from '../../pwa/journal'
import { registerWorker, usePwa } from '../../pwa/lifecycle'
import { vapidBytes } from '../../pwa/subscription'
import { Callout, Group, Outcome, Row, Seg, SettingsPage, SwitchRow } from './shared'

const COPY: Record<PushState, string> = {
  unsupported: 'This browser cannot show notifications. Install the app where it can.',
  insecure: 'Notifications need a secure (HTTPS) connection.',
  blocked: 'The browser or the system blocks notifications. Allow them in its settings first.',
  off: 'The browser asks for permission, then you confirm it is you.',
  unconfirmed: 'The registration is unconfirmed. Turn notifications on to register again.',
  reenable: 'Turn them on again: the device was removed, its subscription changed, or the collector changed its keys.',
  signed_out: 'This registration belongs to a login that ended. Turn notifications on to bind it to this login.',
  enabled: 'Hennery tells this browser when a session needs you.',
}
const supported = () => 'serviceWorker' in navigator && !!navigator.locks && typeof PushManager !== 'undefined' && typeof Notification !== 'undefined'

export default function Browser({ push }: { push: boolean }) {
  const { preference } = useAppearance()
  const tools = useToolDisplay()
  return <SettingsPage title="This browser" lead="How Hennery looks and alerts you on this device. Other devices keep their own settings.">
    <Group title="Look">
      <Row title="Theme" hint="The accent comes from the hat you are in."><Seg<Preference> label="Theme" value={preference} options={[{ value: 'system', label: 'System' }, { value: 'light', label: 'Light' }, { value: 'dark', label: 'Dark' }]} onChange={setAppearance} /></Row>
      <Row title="Tool calls and terminal output" hint="You can still open or close each one."><Seg label="Tool calls and terminal output" value={tools} options={[{ value: 'collapsed', label: 'Collapsed' }, { value: 'expanded', label: 'Expanded' }]} onChange={setToolDisplay} /></Row>
    </Group>
    {push && <Notifications />}
  </SettingsPage>
}

function Notifications() {
  const client = useClient(), pwa = usePwa()
  const [devices, setDevices] = useState<PushSubscriptionItem[]>([]), [key, setKey] = useState('')
  const [inspection, setInspection] = useState<{ subscription: PushSubscription | null; record: PushRecord; matches: boolean } | null>(null)
  const [error, setError] = useState<string | null>(null), [notice, setNotice] = useState<string | null>(null), [busy, setBusy] = useState(false)
  const device = useMemo(() => pwa.registration && key ? new BrowserPush(client, pwa.registration, pushJournal(), key) : null, [client, pwa.registration, key])

  const refresh = useCallback(async () => {
    try {
      const observed = pwa.registration && supported() ? await pushJournal().read() : null
      const [rows, loadedKey] = await Promise.all([pushDevices(client), vapid(client)])
      vapidBytes(loadedKey.public_key)
      if (pwa.registration && supported()) {
        const inspected = await new BrowserPush(client, pwa.registration, pushJournal(), loadedKey.public_key).reconcile(rows, fetch, observed?.generation)
        if (inspected.stale) throw new Error('Another window changed notification settings; refresh to check them.')
        setInspection(inspected)
      }
      setDevices(rows); setKey(loadedKey.public_key); setError(null)
    } catch (err) { setError('Notification settings could not be checked: ' + messageOf(err)) }
  }, [client, pwa.registration])
  useEffect(() => { void refresh() }, [refresh])

  const run = async (action: () => Promise<void>) => {
    setBusy(true); setError(null); setNotice(null)
    try { await action() } catch (err) { setError(messageOf(err)) } finally { setBusy(false) }
  }
  const state = classifyPush({ supported: supported(), secure: globalThis.isSecureContext === true,
    permission: typeof Notification === 'undefined' ? 'default' : Notification.permission,
    subscribed: !!inspection?.subscription, matches: inspection?.matches ?? true,
    record: inspection?.record ?? { generation: 0, enabled: false }, row: devices.find(r => r.id === inspection?.record.id) })
  const canChange = !['unsupported', 'insecure', 'blocked'].includes(state) && !!device
  const iosTab = /iPad|iPhone|iPod/.test(navigator.userAgent) && !window.matchMedia('(display-mode: standalone)').matches && !(navigator as Navigator & { standalone?: boolean }).standalone
  const expires = inspection?.subscription?.expirationTime
  const renewable = state === 'enabled' && expires != null && expires <= Date.now() + 86400000
  const unverified = inspection === null && canChange

  const turnOn = () => {
    // The permission API is invoked in this tap before ANY await.
    const permission = Notification.permission === 'granted' ? Promise.resolve<NotificationPermission>('granted') : Notification.requestPermission()
    void run(async () => {
      await client.confirm()
      if (await permission !== 'granted') { setNotice('Notifications were not turned on. Check the browser or system settings.'); return }
      await device!.enable(); await refresh()
    })
  }
  // Turning off that did not finish everywhere: what is still to remove,
  // so the next try finishes it instead of turning notifications on again.
  const [offLeft, setOffLeft] = useState<{ server: boolean; browser: boolean } | null>(null)
  const turnOff = (serverDone = false) => void run(async () => {
    const result = await device!.disable(serverDone)
    if (!result.server || !result.browser) {
      setOffLeft(result)
      setNotice(!result.server && !result.browser ? 'Removal on the collector and in the browser is unconfirmed. Finish turning them off.' : !result.server ? 'The browser unsubscribed; removal on the collector is unconfirmed. Finish turning them off.' : 'The collector removed the registration; browser cleanup is unconfirmed. Finish turning them off.')
    } else {
      setOffLeft(null)
      setNotice('Notifications are off in this browser.')
    }
    await refresh()
  })

  return <>
    <Group title="Notifications" hint="What they show is set for each hat." foot={renewable || pwa.error ? <>
      {pwa.error && <Button small variant="ghost" onClick={() => void registerWorker()}>Retry worker setup</Button>}
      {renewable && <Button small disabled={busy} onClick={() => void run(async () => { await device!.renew(devices); await refresh() })}>Renew subscription</Button>}
    </> : undefined}>
      <SwitchRow title="Notifications in this browser" hint={offLeft ? 'Turning off did not finish everywhere.' : unverified ? 'The registration has not been verified yet.' : COPY[state]} checked={state === 'enabled' && !offLeft} disabled={busy || !canChange} onChange={on => offLeft ? turnOff(offLeft.server) : on ? turnOn() : turnOff()} />
      {offLeft && <Row title="Finish turning notifications off" hint={offLeft.server ? 'The browser still holds its subscription.' : 'The collector still has this browser registered.'}><Button small disabled={busy} onClick={() => turnOff(offLeft.server)}>Finish turning off</Button></Row>}
      {!pwa.registration && !pwa.error && supported() && globalThis.isSecureContext === true && <Row title="Preparing the offline shell…" />}
      {pwa.error && <Row title="This browser could not prepare offline access" hint="Notifications need the app's worker." />}
    </Group>
    <Outcome error={error} notice={notice} />
    {error && <Button small variant="ghost" disabled={busy} onClick={() => void run(refresh)}>Check again</Button>}
    {iosTab && <Callout>On an iPhone or iPad, add Hennery to the Home Screen first. Notifications only work from there.</Callout>}
    {notice && <span className="sr-only"><Text>{notice}</Text></span>}
  </>
}
