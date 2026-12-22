// The one-time setup (frontend spec §3, kernel spec §3.1; redesign 2026-12
// §2): the owner's password, the address (`public_url`, this page's origin
// unless changed) and the first hat's name, with the token the link carried;
// then the offer of a passkey, which setup's stepped-up session can register
// without a second password. Without a token the page names the command that
// prints the link.
import { useId, useState, type FormEvent, type InputHTMLAttributes } from 'react'
import { registerPasskey, setUp } from '../api/auth'
import { ApiFailure, messageOf } from '../api/errors'
import { HOME } from '../api/next'
import { passkeysSupported, wasDismissed } from '../api/webauthn'
import { useClient } from '../app-client'
import { AuthCard } from '../components/AuthCard'
import { Icon } from '../components/ui'
import { Link, navigate } from '../router'
import { forgetSetupToken, setupToken } from '../setup-token'

const MIN_PASSWORD = 12
const SETUP_COMMAND = 'hennery admin setup-url'

/** Answers after which the token is of no further use. */
const FINAL = ['invalid_setup_token', 'already_set_up']

function Failure({ message }: { message: string }) {
  return (
    <div className="ui-callout ui-callout-fail" role="alert">
      <Icon name="exclamation-circle" size={18} />
      <p>
        <bdi>{message}</bdi>
      </p>
    </div>
  )
}

/** The command that prints the setup link, with a copy button. */
function SetupCommand() {
  const [status, setStatus] = useState('')
  const copy = () => {
    void Promise.resolve()
      .then(() => navigator.clipboard.writeText(SETUP_COMMAND))
      .then(
        () => setStatus('Command copied.'),
        () => setStatus('Copy unavailable. Select the command to copy it.'),
      )
  }
  return (
    <>
      <div className="cmd">
        <code>{SETUP_COMMAND}</code>
        <button type="button" className="btn btn-ghost btn-sm" aria-label="Copy the command" onClick={copy}>
          <Icon name="clipboard-document" size={16} />
          Copy
        </button>
      </div>
      {status && (
        <p className="cmd-status" role="status">
          {status}
        </p>
      )}
    </>
  )
}

export default function Setup() {
  const client = useClient()
  const ids = useId()
  // Whether the form is offered: only a boolean, never a copy of the token,
  // which lives in `setup-token` alone so that forgetting it there forgets it.
  // A final answer withdraws the form: the token it would send is dead.
  const [offered, setOffered] = useState(() => setupToken() !== null)
  const [password, setPassword] = useState('')
  const [confirm, setConfirm] = useState('')
  const [publicUrl, setPublicUrl] = useState(() => location.origin)
  const [hatName, setHatName] = useState('Personal')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [done, setDone] = useState(false)
  const [alreadySetUp, setAlreadySetUp] = useState(false)

  if (done) return <PasskeyOffer />

  const submit = async (e: FormEvent) => {
    e.preventDefault()
    if (password !== confirm) {
      setError('The two passwords differ.')
      return
    }
    // Read at the moment of sending, so a forgotten token is never sent.
    const token = setupToken()
    if (token === null) {
      setOffered(false)
      return
    }
    setError(null)
    setBusy(true)
    try {
      await setUp(client, { token, password, publicUrl, defaultHatName: hatName })
      forgetSetupToken()
      setDone(true)
    } catch (err) {
      if (err instanceof ApiFailure && FINAL.includes(err.code)) {
        forgetSetupToken()
        setOffered(false)
      }
      if (err instanceof ApiFailure && err.code === 'already_set_up') setAlreadySetUp(true)
      setError(messageOf(err))
    } finally {
      setBusy(false)
    }
  }

  if (!offered && alreadySetUp) {
    return (
      <AuthCard title="Hennery is set up already">
        {error && <Failure message={error} />}
        <p className="auth-l">
          Already set up? <Link to="/login">Sign in</Link>
        </p>
      </AuthCard>
    )
  }

  if (!offered) {
    return (
      <AuthCard title="This page needs the setup link" lead="Run this on the collector, then open the link it prints.">
        {error && <Failure message={error} />}
        <SetupCommand />
        <p className="auth-l">
          Already set up? <Link to="/login">Sign in</Link>
        </p>
      </AuthCard>
    )
  }

  const field = (
    name: string,
    label: string,
    input: Omit<InputHTMLAttributes<HTMLInputElement>, 'id' | 'className' | 'aria-describedby'>,
    hint?: string,
  ) => (
    <div className="field">
      <label className="field-label" htmlFor={`${ids}-${name}`}>
        {label}
      </label>
      <input
        id={`${ids}-${name}`}
        className="text-input"
        aria-describedby={hint ? `${ids}-${name}-hint` : undefined}
        {...input}
      />
      {hint && (
        <span id={`${ids}-${name}-hint`} className="ui-hint">
          {hint}
        </span>
      )}
    </div>
  )

  return (
    <AuthCard title="Set up Hennery" lead="You do this once. Everything can be changed later.">
      <form onSubmit={submit}>
        {field(
          'password',
          'Password',
          {
            type: 'password',
            autoComplete: 'new-password',
            minLength: MIN_PASSWORD,
            required: true,
            value: password,
            onChange: (e) => setPassword(e.target.value),
          },
          `At least ${MIN_PASSWORD} characters.`,
        )}
        {field('confirm', 'Password again', {
          type: 'password',
          autoComplete: 'new-password',
          minLength: MIN_PASSWORD,
          required: true,
          value: confirm,
          onChange: (e) => setConfirm(e.target.value),
        })}
        {field(
          'address',
          'Address',
          { type: 'url', required: true, value: publicUrl, onChange: (e) => setPublicUrl(e.target.value) },
          'Where your browser and your hosts reach Hennery.',
        )}
        {field(
          'hat',
          'First hat',
          { maxLength: 64, required: true, value: hatName, onChange: (e) => setHatName(e.target.value) },
          'A hat groups sessions, for example work and private. New sessions go here until you add folders to other hats.',
        )}
        {error && <Failure message={error} />}
        <button type="submit" className="btn btn-primary auth-b" disabled={busy}>
          Set up
        </button>
      </form>
    </AuthCard>
  )
}

/** After setup: add a passkey now, or skip. */
function PasskeyOffer() {
  const client = useClient()
  const labelId = useId()
  const [label, setLabel] = useState('This device')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [added, setAdded] = useState(false)
  const supported = passkeysSupported()

  const add = async (e: FormEvent) => {
    e.preventDefault()
    setError(null)
    setBusy(true)
    try {
      await registerPasskey(client, label)
      setAdded(true)
    } catch (err) {
      if (!wasDismissed(err)) setError(messageOf(err))
    } finally {
      setBusy(false)
    }
  }

  const lead =
    supported && !added
      ? 'You are signed in. Add a passkey and you will not need the password on this device.'
      : 'You are signed in.'
  return (
    <AuthCard title="Hennery is ready" lead={<span role="status">{lead}</span>}>
      {added ? (
        <p className="auth-l" role="status">
          Your passkey is added: sign in with it next time.
        </p>
      ) : supported ? (
        <form onSubmit={add}>
          <div className="field">
            <label className="field-label" htmlFor={labelId}>
              Passkey name
            </label>
            <input
              id={labelId}
              className="text-input"
              maxLength={64}
              required
              value={label}
              onChange={(e) => setLabel(e.target.value)}
            />
          </div>
          {error && <Failure message={error} />}
          <button type="submit" className="btn btn-primary auth-b" disabled={busy}>
            <Icon name="finger-print" size={18} />
            Add passkey
          </button>
        </form>
      ) : null}
      <button type="button" className="btn btn-ghost auth-b" onClick={() => navigate(HOME)}>
        {added || !supported ? 'Continue' : 'Skip for now'}
      </button>
    </AuthCard>
  )
}
