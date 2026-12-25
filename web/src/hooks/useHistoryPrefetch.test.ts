import { act, renderHook } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { PREFETCH_PAGES, useHistoryPrefetch, type HistoryPrefetch } from './useHistoryPrefetch'

afterEach(() => {
  vi.useRealTimers()
  // @ts-expect-error a stub between tests
  delete window.requestIdleCallback
  // @ts-expect-error a stub between tests
  delete window.cancelIdleCallback
  Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' })
})

/** A `load` whose answers the test gives, in order; each call recorded. */
function loader(...answers: boolean[]) {
  const calls: (number | undefined)[] = []
  const pending: ((got: boolean) => void)[] = []
  const load = vi.fn((entries?: number) => {
    calls.push(entries)
    const answer = answers.shift()
    if (answer !== undefined) return Promise.resolve(answer)
    return new Promise<boolean>(resolve => pending.push(resolve))
  })
  return { load, calls, pending }
}

function hook(initial: Partial<HistoryPrefetch> & { load: HistoryPrefetch['load'] }) {
  return renderHook((props: HistoryPrefetch) => useHistoryPrefetch(props), {
    initialProps: { ready: true, cancel: false, loads: 1, ...initial },
  })
}

describe('useHistoryPrefetch', () => {
  it('reads two pages after the first, one at a time, each once the browser is idle', async () => {
    vi.useFakeTimers()
    const idle: (() => void)[] = []
    window.requestIdleCallback = vi.fn((cb: IdleRequestCallback, options?: IdleRequestOptions) => {
      // Its own limit: a busy page still gets its pages.
      expect(options?.timeout).toBeGreaterThan(0)
      idle.push(() => cb({ didTimeout: false, timeRemaining: () => 50 }))
      return idle.length
    }) as unknown as typeof requestIdleCallback
    window.cancelIdleCallback = vi.fn()
    const { load, calls } = loader(true, true)
    const { result } = hook({ load, entries: 40 })
    expect(PREFETCH_PAGES).toBe(2)
    // Nothing before the browser is idle.
    expect(calls).toEqual([])
    expect(idle).toHaveLength(1)
    await act(async () => { idle[0](); await Promise.resolve() })
    expect(calls).toEqual([40])
    expect(result.current.done).toBe(1)
    // The second waits for idle again, after the first came.
    expect(idle).toHaveLength(2)
    await act(async () => { idle[1](); await Promise.resolve() })
    expect(calls).toEqual([40, 40])
    expect(result.current.done).toBe(2)
    // No third.
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(idle).toHaveLength(2)
    expect(calls).toHaveLength(2)
  })

  it('waits for the first page, and with no requestIdleCallback waits a moment instead', async () => {
    vi.useFakeTimers()
    const { load, calls } = loader(true, true)
    const { rerender } = hook({ load, ready: false })
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toEqual([])
    rerender({ ready: true, cancel: false, loads: 1, load })
    expect(calls).toEqual([])
    await act(async () => { vi.advanceTimersByTime(199) })
    expect(calls).toEqual([])
    await act(async () => { vi.advanceTimersByTime(1) })
    expect(calls).toEqual([undefined])
    await act(async () => { vi.advanceTimersByTime(200) })
    expect(calls).toEqual([undefined, undefined])
  })

  it('a page that fails ends the run; a new first page starts one more', async () => {
    vi.useFakeTimers()
    const { load, calls } = loader(false, true, true, true)
    const { result, rerender } = hook({ load })
    await act(async () => { vi.advanceTimersByTime(200) })
    expect(calls).toHaveLength(1)
    expect(result.current.done).toBe(2)
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toHaveLength(1)
    // A resync replaced the items: two pages again, and no more.
    rerender({ ready: true, cancel: false, loads: 2, load })
    expect(result.current.done).toBe(0)
    await act(async () => { vi.advanceTimersByTime(200) })
    await act(async () => { vi.advanceTimersByTime(200) })
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toHaveLength(3)
    expect(result.current.done).toBe(2)
  })

  it('a hidden tab reads nothing until it is shown again', async () => {
    vi.useFakeTimers()
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' })
    const { load, calls } = loader(true, true)
    hook({ load })
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toEqual([])
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' })
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')) })
    await act(async () => { vi.advanceTimersByTime(200) })
    expect(calls).toHaveLength(1)
    // Hidden again between the pages: the second waits too.
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' })
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toHaveLength(1)
    Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'visible' })
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')) })
    await act(async () => { vi.advanceTimersByTime(200) })
    expect(calls).toHaveLength(2)
  })

  it('a jump ends the run for good; a page in flight still counts, and unmounting asks for nothing more', async () => {
    vi.useFakeTimers()
    const { load, calls, pending } = loader()
    const { result, rerender, unmount } = hook({ load })
    await act(async () => { vi.advanceTimersByTime(200) })
    expect(calls).toHaveLength(1)
    rerender({ ready: true, cancel: true, loads: 1, load })
    expect(result.current.done).toBe(2)
    await act(async () => { pending[0](true) })
    rerender({ ready: true, cancel: false, loads: 1, load })
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toHaveLength(1)
    // A new run, then the view goes.
    rerender({ ready: true, cancel: false, loads: 2, load })
    unmount()
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toHaveLength(1)
  })

  it('not ready between the pages (an error standing, the limit reached) pauses the run', async () => {
    vi.useFakeTimers()
    const { load, calls } = loader(true, true)
    const { rerender } = hook({ load, entries: 100 })
    await act(async () => { vi.advanceTimersByTime(200) })
    expect(calls).toEqual([100])
    rerender({ ready: false, cancel: false, loads: 1, load, entries: 100 })
    await act(async () => { vi.advanceTimersByTime(5000) })
    expect(calls).toHaveLength(1)
    // Ready again, with what is left to the limit.
    rerender({ ready: true, cancel: false, loads: 1, load, entries: 30 })
    await act(async () => { vi.advanceTimersByTime(200) })
    expect(calls).toEqual([100, 30])
  })
})
