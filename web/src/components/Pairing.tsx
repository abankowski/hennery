// "Add a host" (frontend spec §8, kernel spec §4.1, redesign 2026-12
// `HostPair`): a one-time pairing code, minted behind a step-up, and the
// exact command that pairs a machine with it, with a countdown to its
// expiry, in a dialog over the Hosts page.
//
// The code is shown once. It lives in the Hosts screen's state and this
// dialog only: never in the address bar, the title, storage or the console.
// It is dropped from the page when it expires, when a new host pairs, and
// when the dialog closes or unmounts. Expired or paired, the code is spent:
// the dialog tells Hosts, which drops it and offers a new one while the
// dialog still says what happened.
import { useEffect, useRef, useState } from 'react'
import { hosts as listHosts } from '../api/manage'
import { useClient } from '../app-client'
import type { HostItem } from '../generated/protocol'
import { Text } from '../lib/text'
import Dialog from './Dialog'
import { Button, Icon } from './ui'

/** A code is dead 600 s after minting (kernel spec §4.1): the countdown
 *  never shows more, whatever the clocks say. */
export const CODE_LIFETIME_S = 600
/** How often the host list is read while a code waits for its host. */
export const PAIRED_POLL_MS = 3000

/** What "Add host" got: the minted code, where hosts reach the collector,
 *  and the hosts paired before it, read just before the mint. */
export interface Minted {
  code: string
  publicUrl: string
  known: string[]
}

type Stage = { kind: 'live' } | { kind: 'expired' } | { kind: 'paired'; host: HostItem }

interface Props {
  /** `null` once the code is spent. */
  minted: Minted | null
  onPaired: () => void
  /** The code expired or a host paired with it: it is of no use now. */
  onSpent: () => void
  /** A new code is wanted in place of the spent one. */
  onAgain: () => void
  /** Whether a new code is being minted. */
  minting?: boolean
  onClose: () => void
  /** Where focus goes back to when the dialog closes. */
  returnTo?: HTMLElement | null
}

export default function Pairing({ minted, onPaired, onSpent, onAgain, minting = false, onClose, returnTo }: Props) {
  const client = useClient()
  const [stage, setStage] = useState<Stage>({ kind: 'live' })
  // Counted from the answer's arrival, on the monotonic clock: the server's
  // `expires_at` is minted on its clock, and this browser's may be off by
  // more than the lifetime. The code dies within the network's delay of
  // this.
  const [deadline] = useState(() => performance.now() + CODE_LIFETIME_S * 1000)
  const [left, setLeft] = useState(CODE_LIFETIME_S)
  const [copied, setCopied] = useState<string | null>(null)
  const before = useRef(new Set(minted?.known))
  // The parent's callbacks, current at each tick, without restarting the
  // poll whenever the parent renders.
  const told = useRef({ onPaired, onSpent })
  told.current = { onPaired, onSpent }

  // The countdown, and the code's end at zero.
  const counting = stage.kind === 'live'
  useEffect(() => {
    if (!counting) return
    const tick = () => {
      const s = Math.max(0, Math.ceil((deadline - performance.now()) / 1000))
      setLeft(s)
      if (s === 0) {
        setStage({ kind: 'expired' })
        told.current.onSpent()
      }
    }
    tick()
    const timer = setInterval(tick, 1000)
    return () => clearInterval(timer)
  }, [counting, deadline])

  // A host that pairs while the code is live ends it here: the code is
  // spent. A tick while a read is still out is skipped, so reads never
  // pile up on a slow link.
  const waiting = stage.kind === 'live'
  useEffect(() => {
    if (!waiting) return
    let live = true
    let reading = false
    const timer = setInterval(() => {
      if (reading) return
      reading = true
      listHosts(client).then(
        (list) => {
          reading = false
          const fresh = list.find((h) => !before.current.has(h.host_id))
          if (live && fresh) {
            setStage({ kind: 'paired', host: fresh })
            told.current.onSpent()
            told.current.onPaired()
          }
        },
        () => {
          // A failed read is tried again at the next tick.
          reading = false
        },
      )
    }, PAIRED_POLL_MS)
    return () => {
      live = false
      clearInterval(timer)
    }
  }, [client, waiting])

  const command = minted ? `hennery host join ${minted.publicUrl} ${minted.code}` : ''
  const copy = () => {
    if (!navigator.clipboard?.writeText) { setCopied('Copy unavailable. Select the command above to copy it.'); return }
    void navigator.clipboard.writeText(command).then(() => setCopied('Command copied.'), () => setCopied('Copy unavailable. Select the command above to copy it.'))
  }
  const footer = stage.kind === 'live'
    ? <Button variant="ghost" onClick={onClose}>Hide the code</Button>
    : <><Button variant="ghost" onClick={onClose}>Close</Button>{stage.kind === 'expired' && <Button variant="primary" onClick={onAgain} disabled={minting}>New code</Button>}</>
  return (
    <Dialog title="Add a host" onClose={onClose} footer={footer} returnTo={returnTo}>
      {stage.kind === 'live' && minted && (
        <>
          <ol className="pair-steps"><li>Open a terminal on the new computer, with Hennery installed.</li><li>Run this command:</li></ol>
          <div className="cmd"><code aria-label="Pairing command">{command}</code><Button small variant="secondary" aria-label="Copy command" onClick={copy}><Icon name="clipboard-document" size={14} />Copy</Button></div>
          {copied && <p role="status" className="ns-note">{copied}</p>}
          <p className="ns-note"><Icon name="clock" size={16} /><span>The code works once, for <span role="timer" aria-live="off">{formatLeft(left)}</span> more. Without the code in the command, Hennery asks for it, so it stays out of your shell history.</span></p>
          <p className="waitl" role="status"><i aria-hidden="true" />Waiting for the computer to connect</p>
        </>
      )}
      {stage.kind === 'expired' && <p role="status">The code has expired. Add a host again for a new one.</p>}
      {stage.kind === 'paired' && (
        <p role="status">
          Paired: <Text>{stage.host.name}</Text>
        </p>
      )}
    </Dialog>
  )
}

/** `m:ss`. */
export function formatLeft(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds))
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
}
