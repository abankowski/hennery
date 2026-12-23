import { act, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import CollectorDown from './CollectorDown'

afterEach(() => vi.useRealTimers())

it('names what failed, tries again on the button, and counts down to a try of its own', () => {
  vi.useFakeTimers()
  const onRetry = vi.fn()
  render(<CollectorDown error="Failed to fetch" onRetry={onRetry} />)
  expect(screen.getByRole('heading', { name: 'Hennery does not answer' })).toBeInTheDocument()
  expect(screen.getByRole('alert')).toHaveTextContent('Failed to fetch')
  expect(screen.getByRole('status')).toHaveTextContent('Trying again in 20 seconds.')
  fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
  expect(onRetry).toHaveBeenCalledTimes(1)
  // One tick a second: each re-render arms the next.
  for (let i = 0; i < 19; i++) act(() => vi.advanceTimersByTime(1_000))
  expect(screen.getByRole('status')).toHaveTextContent('Trying again in 1 second.')
  expect(onRetry).toHaveBeenCalledTimes(1)
  act(() => vi.advanceTimersByTime(1_000))
  expect(onRetry).toHaveBeenCalledTimes(2)
  expect(screen.getByRole('status')).toHaveTextContent('Trying again…')
})
