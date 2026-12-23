import { expect, it, vi } from 'vitest'
import { act, render, screen } from '@testing-library/react'
import LaunchConfig, { ConfigControl, catalogAge, requestFor } from './LaunchConfig'
import type { LaunchContext } from './CatalogContext'
import { catalog } from '../test-launch-catalog'

it.each(['loading', 'ready', 'unavailable'] as const)('uses agent defaults immediately without a %s preview', state => {
  const context: LaunchContext = { key: 'context', read: true, state, catalog: null, defaults: null, shared: null }
  expect(requestFor(context, {})).toEqual({})
})

it('uses saved catalogs for operator choices without changing their freshness', () => {
  const saved = { ...catalog, freshness: 'cached' as const, saved_at: 1 }
  expect(requestFor({ key: 'context', read: true, state: 'ready', catalog: saved, defaults: null, shared: null }, { model: 'sonnet' })?.model).toBe('sonnet')
  // Without a catalogue, "agent default" over a hat's or all hats' value leaves the field out, and a hat's v1 beats the protocol for all hats.
  const blind = { key: 'context', read: true, state: 'ready' as const, catalog: null, defaults: { hat_id: 'hat', agent: 'claude', revision: 1, config: { protocol: 'v1' as const, mode: 'bypassPermissions' } }, shared: { agent: 'claude', revision: 1, config: { protocol: 'v2' as const, model: 'shared' } } }
  expect(requestFor(blind, { mode: null })).toEqual({ protocol: 'v1', model: 'shared' })
  expect(requestFor(blind, { model: null, protocol: null })).toEqual({ mode: 'bypassPermissions' })
  expect(saved.freshness).toBe('cached')
})

it.each(['loading', 'ready', 'unavailable'] as const)('always sends hat overrides without a %s catalog', state => {
  const context: LaunchContext = { key: 'context', read: true, state, catalog: null, defaults: { hat_id: 'hat', agent: 'claude', revision: 1, config: { mode: 'default', model: 'saved-model', axes: { fast: false } } }, shared: null }
  expect(requestFor(context, {})).toEqual({ mode: 'default', model: 'saved-model', axes: { fast: false } })
})

it('shows the saved catalog age and clamps future observations', () => {
  vi.spyOn(Date, 'now').mockReturnValue(7200_000)
  try {
    expect(catalogAge(undefined)).toBe('')
    expect(catalogAge(8000)).toBe('saved just now')
    expect(catalogAge(7100)).toBe('saved 1 min ago')
    expect(catalogAge(0)).toBe('saved 2 h ago')
  } finally { vi.restoreAllMocks() }
})

it('keeps an unsupported saved permission requirement in the request', () => {
  const context: LaunchContext = { key: 'context', read: true, state: 'ready', catalog, defaults: { hat_id: 'hat', agent: 'claude', revision: 1, config: { mode: 'retired-safe-mode' } }, shared: null }
  expect(requestFor(context, {})?.mode).toBe('retired-safe-mode')
})

it('preserves explicit false for opaque axis names without a catalog', () => {
  const context: LaunchContext = { key: 'context', read: true, state: 'loading', catalog: null, defaults: null, shared: null }
  expect(requestFor(context, JSON.parse('{"__proto__":false}'))?.axes).toEqual(JSON.parse('{"__proto__":false}'))
})

it('distinguishes an unknown boolean baseline from an explicit Off', () => {
  const option = { id: 'fast', name: 'Fast', kind: 'boolean' as const, current: false }
  const view = render(<ConfigControl option={option} value={undefined} inherited onChange={vi.fn()} />)
  expect(screen.getByRole('checkbox', { name: 'Fast · agent default' })).not.toBeChecked()
  view.rerender(<ConfigControl option={option} value={false} inherited onChange={vi.fn()} />)
  expect(screen.getByRole('checkbox', { name: 'Fast · inherited' })).not.toBeChecked()
})

it('keeps a nonsecurity fallback notice visible with settings collapsed', () => {
  const context: LaunchContext = { key: 'context', read: true, state: 'ready', catalog, defaults: { hat_id: 'hat', agent: 'claude', revision: 1, config: { model: 'removed' } }, shared: null }
  render(<LaunchConfig context={context} picks={{}} onPicks={vi.fn()} expanded={false} onExpanded={vi.fn()} />)
  expect(screen.getByRole('status')).toHaveTextContent('Saved model “removed” is unavailable on this host; using opus.')
})

it('updates saved age over time and cleans up its timer', () => {
  vi.useFakeTimers()
  vi.setSystemTime(7200_000)
  try {
    const context: LaunchContext = { key: 'context', read: true, state: 'ready', catalog: { ...catalog, saved_at: 7190 }, defaults: null, shared: null }
    const view = render(<LaunchConfig context={context} picks={{}} onPicks={vi.fn()} expanded={false} onExpanded={vi.fn()} />)
    expect(screen.getByText('saved just now', { exact: true })).toBeVisible()
    act(() => { vi.advanceTimersByTime(60_000) })
    expect(screen.getByText('saved 1 min ago', { exact: true })).toBeVisible()
    view.unmount()
    expect(vi.getTimerCount()).toBe(0)
  } finally { vi.useRealTimers() }
})

it('without a catalogue, the summary shows the saved values the request will carry, the mode first of all', () => {
  const context: LaunchContext = { key: 'context', read: true, state: 'unavailable', catalog: null, defaults: { hat_id: 'hat', agent: 'claude', revision: 1, config: { mode: 'bypassPermissions' } }, shared: { agent: 'claude', revision: 1, config: { model: 'sonnet', axes: { fast: true } } } }
  render(<LaunchConfig context={context} picks={{}} onPicks={vi.fn()} expanded={false} onExpanded={vi.fn()} />)
  expect(screen.getByRole('button', { name: 'Session settings' })).toHaveTextContent('Settings: Model: sonnet · Mode: bypassPermissions · fast: On')
})
