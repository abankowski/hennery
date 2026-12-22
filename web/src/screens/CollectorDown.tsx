// The collector does not answer (redesign 2026-12 §2, board CollectorDown):
// what the browser could not do, "Try again", and a countdown to the next
// try of its own. Mounted anew for each attempt, so the countdown starts over.
import { useEffect, useState } from 'react'
import { AuthCard } from '../components/AuthCard'
import { Icon } from '../components/ui'

export const RETRY_SECONDS = 20

export default function CollectorDown({ error, onRetry }: { error: string; onRetry: () => void }) {
  const [left, setLeft] = useState(RETRY_SECONDS)
  useEffect(() => {
    if (left <= 0) {
      onRetry()
      return
    }
    const timer = setTimeout(() => setLeft((n) => n - 1), 1000)
    return () => clearTimeout(timer)
  }, [left, onRetry])
  return (
    <AuthCard
      title="Hennery does not answer"
      lead="The collector is off, or this device cannot reach it. Your agents keep working on their hosts."
    >
      <p className="form-error" role="alert">
        <bdi>{error}</bdi>
      </p>
      <button type="button" className="btn btn-primary auth-b" onClick={onRetry}>
        <Icon name="arrow-path" size={18} />
        Try again
      </button>
      <p className="auth-l" role="status">
        {left > 0 ? `Trying again in ${left} ${left === 1 ? 'second' : 'seconds'}.` : 'Trying again…'}
      </p>
    </AuthCard>
  )
}
