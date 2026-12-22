// The step-up dialog (frontend spec §3, kernel spec §3.4; redesign 2026-12
// `StepUp`): a refused request waits while the owner confirms with a
// passkey, or else the password; then the client sends it once more. It
// sits over the page, so nothing under it unmounts and forms keep their
// input.
import { useEffect, useState, type FormEvent } from 'react'
import { finishPasskeyStepUp, getOptions, startPasskeyStepUp, stepUpWithPassword } from '../api/auth'
import { ApiFailure, messageOf } from '../api/errors'
import { passkeysSupported, wasDismissed } from '../api/webauthn'
import type { PasskeyCeremony } from '../generated/protocol'
import { useClient } from '../app-client'
import Dialog from './Dialog'
import { Button, Icon, Input } from './ui'

interface Props {
  onDone: () => void
  onCancel: () => void
  returnTo?: HTMLElement | null
}

export default function StepUpDialog({ onDone, onCancel, returnTo }: Props) {
  const client = useClient()
  const [ceremony, setCeremony] = useState<PasskeyCeremony | null>(null)
  const [password, setPassword] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  // The passkey's options are fetched first, so the click that follows can
  // open the browser's prompt at once (a prompt needs the click itself).
  useEffect(() => {
    if (!passkeysSupported()) return
    let live = true
    startPasskeyStepUp(client)
      .then((c) => live && setCeremony(c))
      .catch(() => {
        // No passkeys, or none usable here: the password remains.
      })
    return () => {
      live = false
    }
  }, [client])

  const withPasskey = async () => {
    if (!ceremony) return
    setError(null)
    let credential: Credential | null
    try {
      credential = await navigator.credentials.get(getOptions(ceremony))
    } catch (err) {
      if (!wasDismissed(err)) setError(messageOf(err))
      return
    }
    setBusy(true)
    try {
      await finishPasskeyStepUp(client, ceremony, credential)
      onDone()
    } catch (err) {
      setError(messageOf(err))
      // A ceremony is single use: another try needs a new one.
      setCeremony(null)
      startPasskeyStepUp(client).then(setCeremony, () => {})
    } finally {
      setBusy(false)
    }
  }

  const withPassword = async (e: FormEvent) => {
    e.preventDefault()
    setError(null)
    setBusy(true)
    try {
      await stepUpWithPassword(client, password)
      onDone()
    } catch (err) {
      setError(
        err instanceof ApiFailure && err.code === 'rate_limited'
          ? `Too many attempts. Try again in ${err.retryAfter ?? 60} s.`
          : messageOf(err),
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog title="Confirm it is you" busy={busy} onClose={onCancel} returnTo={returnTo} footer={<>
      <Button variant="ghost" onClick={onCancel} disabled={busy}>Cancel</Button>
      <Button type="submit" form="step-up-form" disabled={busy || password === ''}>Confirm</Button>
    </>}>
      <p className="sp-dialog-lead">This change needs it. You will not be asked again for a few minutes.</p>
      {ceremony && <>
        <Button variant="primary" className="auth-b" onClick={() => void withPasskey()} disabled={busy}><Icon name="finger-print" size={18} />Use passkey</Button>
        <div className="auth-or"><span>or</span></div>
      </>}
      <form id="step-up-form" className="wk-editor" onSubmit={e => void withPassword(e)}>
        <Input label="Password" type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} required data-autofocus={ceremony ? undefined : true} />
        {error && <p className="form-error" role="alert"><bdi>{error}</bdi></p>}
      </form>
    </Dialog>
  )
}
