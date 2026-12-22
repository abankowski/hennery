// Account (redesign 2026-12 §9, `SettingsAccount`): how you sign in (the
// password, your passkeys), where you are signed in, and the devices that
// get notifications. Removing a passkey or signing a device out is
// confirmed; a refusal is shown in the dialog.
import { useState, type FormEvent } from 'react'
import { passkeys, registerPasskey, removePasskey } from '../api/auth'
import { authDevices, pushDevices, removePush, revokeDevice } from '../api/device'
import { messageOf } from '../api/errors'
import { useClient } from '../app-client'
import ConfirmDialog from '../components/ConfirmDialog'
import Dialog from '../components/Dialog'
import SignOut from '../components/SignOut'
import { Button, Icon, Input } from '../components/ui'
import type { AuthSessionItem, PasskeyItem, PushSubscriptionItem } from '../generated/protocol'
import { useResource } from '../hooks/useResource'
import { Text, visible } from '../lib/text'
import { completeLogout } from '../pwa/logout'
import { Group, Outcome, Row, SettingsPage } from './settings/shared'
import { agoWords, browserName, dayWords } from './settings/time'

export default function Settings({ push, sessions }: { push: boolean; sessions: boolean }) {
  return <SettingsPage title="Account" lead="How you sign in, and which devices are yours.">
    <SignIn />
    <SignedIn />
    {push && sessions && <PushDevices />}
  </SettingsPage>
}

function SignIn() {
  const client = useClient()
  const keys = useResource(() => passkeys(client), [client])
  const [adding, setAdding] = useState(false), [remove, setRemove] = useState<PasskeyItem | null>(null)
  const supported = typeof PublicKeyCredential !== 'undefined' && !!navigator.credentials?.create
  return <>
    <Group title="Sign-in" label="Sign-in" action={<Button small disabled={!supported || !keys.data} onClick={() => setAdding(true)}><Icon name="plus" size={14} />Add passkey</Button>}>
      <Row title="Password" hint={<>Asked again before sensitive changes. To reset it, run <code>hennery admin reset-password</code> on the collector.</>} />
      {keys.error && <Row title="Passkeys could not be read" hint={<Text>{keys.error}</Text>}><Button small variant="ghost" onClick={keys.reload}>Retry passkeys</Button></Row>}
      {!keys.data && !keys.error && <Row title="Loading passkeys…" />}
      {keys.data?.map(key => <Row key={key.id} icon={<span className="sp-row-icon" aria-hidden="true"><Icon name="finger-print" size={18} /></span>} title={<Text>{key.label}</Text>} hint={key.last_used_at ? `Passkey, last used ${agoWords(key.last_used_at)}` : 'Passkey, not used yet'}>
        <Button small aria-label={`Remove ${visible(key.label)}`} onClick={() => setRemove(key)}>Remove</Button>
      </Row>)}
      {keys.data?.length === 0 && <Row title="No passkeys yet" hint={supported ? 'A passkey signs you in and confirms sensitive changes without the password.' : 'Passkeys are unavailable in this browser. Use your password to sign in.'} />}
    </Group>
    {adding && <AddPasskey onAdded={key => { keys.set(rows => [...(rows ?? []), key]); setAdding(false) }} onClose={() => setAdding(false)} />}
    {remove && <ConfirmDialog title="Remove this passkey?" confirm="Remove passkey" danger returnFocus={() => document.querySelector('.sp-head h1')} onClose={() => setRemove(null)} action={async () => { await removePasskey(client, remove.id); keys.set(rows => (rows ?? []).filter(key => key.id !== remove.id)) }}>
      <p>Remove <Text>{remove.label}</Text>? You can still sign in with your password or another passkey.</p>
    </ConfirmDialog>}
  </>
}

function AddPasskey({ onAdded, onClose }: { onAdded: (key: PasskeyItem) => void; onClose: () => void }) {
  const client = useClient()
  const [label, setLabel] = useState(''), [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null)
  const submit = async (e: FormEvent) => {
    e.preventDefault()
    if (busy) return
    setBusy(true); setError(null)
    try { onAdded(await registerPasskey(client, label.trim())) } catch (err) { setError(messageOf(err)) } finally { setBusy(false) }
  }
  return <Dialog title="Add a passkey" busy={busy} onClose={onClose} footer={<><Button variant="ghost" onClick={onClose} disabled={busy}>Cancel</Button><Button variant="primary" type="submit" form="add-passkey" disabled={busy}>Add passkey</Button></>}>
    <p className="sp-dialog-lead">Your browser or password manager makes the passkey. Name it after the device that holds it.</p>
    <form id="add-passkey" className="wk-editor" onSubmit={e => void submit(e)}>
      <Input label="Passkey label" value={label} maxLength={64} disabled={busy} onChange={e => setLabel(e.target.value)} data-autofocus />
      {error && <p className="form-error" role="alert"><Text>{error}</Text></p>}
    </form>
  </Dialog>
}

function SignedIn() {
  const client = useClient()
  const logins = useResource(() => authDevices(client), [client])
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null), [out, setOut] = useState<AuthSessionItem | null>(null)
  return <>
    <Group title="Where you are signed in" hint="Signing a device out also stops its notifications.">
      {logins.error && <Row title="Signed-in devices could not be read" hint={<Text>{logins.error}</Text>}><Button small variant="ghost" onClick={logins.reload}>Retry devices</Button><SignOut className="btn btn-secondary btn-sm" /></Row>}
      {!logins.data && !logins.error && <Row title="Loading signed-in devices…" />}
      {logins.data?.map(row => <Row key={row.id} icon={<span className="sp-row-icon" aria-hidden="true"><Icon name="computer-desktop" size={18} /></span>} title={<Text>{browserName(row.user_agent)}</Text>} hint={`${row.current ? 'Active now' : `Active ${agoWords(row.last_seen_at)}`}, signs out on ${dayWords(row.expires_at)}`}>
        {row.current && <span className="ui-status ui-status-run"><Icon name="check-circle" size={14} />This device</span>}
        <Button small disabled={busy} onClick={() => setOut(row)}>Sign out</Button>
      </Row>)}
    </Group>
    <Outcome error={error} />
    {out && <ConfirmDialog title={out.current ? 'Sign out of this device?' : `Sign out ${browserName(out.user_agent)}?`} confirm="Sign out" returnFocus={() => document.querySelector('.sp-head h1')} onClose={() => setOut(null)} action={async () => {
      setBusy(true); setError(null)
      try { await revokeDevice(client, out.id); if (out.current) await completeLogout(client); else logins.reload() } catch (err) { setError(messageOf(err)); throw err } finally { setBusy(false) }
    }}>
      <p>{out.current ? 'This browser goes to the sign-in screen. Its notifications stop.' : 'That device goes to the sign-in screen the next time it asks. Its notifications stop.'}</p>
    </ConfirmDialog>}
  </>
}

function PushDevices() {
  const client = useClient()
  const devices = useResource(() => pushDevices(client), [client])
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null), [remove, setRemove] = useState<PushSubscriptionItem | null>(null)
  return <>
    <Group title="Devices that get notifications" hint="Turn a device on from its own browser, under This browser.">
      {devices.error && <Row title="Devices could not be read" hint={<Text>{devices.error}</Text>}><Button small variant="ghost" onClick={devices.reload}>Retry devices</Button></Row>}
      {!devices.data && !devices.error && <Row title="Loading devices…" />}
      {devices.data?.length === 0 && <Row title="No device yet" hint="Notifications are off everywhere until you turn them on in a browser." />}
      {devices.data?.map(row => <Row key={row.id} icon={<span className="sp-row-icon" aria-hidden="true"><Icon name="bell" size={18} /></span>} title={<Text>{row.device_label}</Text>} hint={row.last_error ? <>Last delivery failed: <Text>{row.last_error}</Text></> : row.last_success_at ? `Last push accepted ${agoWords(row.last_success_at)}` : row.signed_out ? 'Its login ended; it can still receive pushes.' : 'No push accepted yet'}>
        <Button small disabled={busy} aria-label={`Remove ${visible(row.device_label)}`} onClick={() => setRemove(row)}>Remove</Button>
      </Row>)}
    </Group>
    <Outcome error={error} />
    {remove && <ConfirmDialog title="Stop notifications on this device?" confirm="Remove device" danger returnFocus={() => document.querySelector('.sp-head h1')} onClose={() => setRemove(null)} action={async () => {
      setBusy(true); setError(null)
      try { await removePush(client, { id: remove.id }); devices.set(rows => (rows ?? []).filter(r => r.id !== remove.id)) } catch (err) { setError(messageOf(err)); throw err } finally { setBusy(false) }
    }}>
      <p><Text>{remove.device_label}</Text> gets no more notifications. It stays signed in.</p>
    </ConfirmDialog>}
  </>
}
