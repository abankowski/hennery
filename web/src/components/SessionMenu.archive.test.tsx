import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { expect, it, vi } from 'vitest'
import { routed, json } from '../test-stream'
import SessionMenu from './SessionMenu'

it.each(['active', 'closed'])('confirms archive for %s sessions and sends one request', async lifecycle => {
  const s = routed(() => json({}))
  render(<SessionMenu id="s/1" lifecycle={lifecycle} canPark={false} onDeleted={vi.fn()} />, { wrapper: s.wrapper })
  const trigger = screen.getByRole('button', { name: 'Session actions' })
  fireEvent.click(trigger)
  await waitFor(() => expect(screen.getByRole('switch', { name: 'Do not park' })).toBeEnabled())
  const label = lifecycle === 'closed' ? 'Archive' : 'Close & Archive'
  const archive = screen.getByRole('button', { name: label })
  expect(archive).toHaveClass('warning')
  expect(archive.nextElementSibling?.tagName).toBe('HR')
  if (lifecycle === 'active') expect(screen.getByRole('button', { name: 'Close' })).not.toHaveClass('warning', 'danger')
  fireEvent.click(archive)
  const dialog = screen.getByRole('dialog')
  expect(dialog).toHaveTextContent('history')
  expect(dialog).toHaveTextContent('cannot be resumed')
  expect(s.calls.filter(c => c.method === 'POST')).toEqual([])
  fireEvent.click(within(dialog).getByRole('button', { name: label }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(s.calls.filter(c => c.method === 'POST').map(c => c.path)).toEqual([`/api/sessions/s%2F1/${lifecycle === 'closed' ? 'archive' : 'close'}`])
  const body = s.fetch.mock.calls.find(c => c[1]?.method === 'POST')?.[1]?.body
  expect(body === undefined ? undefined : JSON.parse(String(body))).toEqual(lifecycle === 'closed' ? undefined : { archive: true })
  await waitFor(() => expect(trigger).toHaveFocus())
})

it.each(['active', 'closed'])('cancels archive of %s without sending it', async lifecycle => {
  const s = routed(() => json({}))
  render(<SessionMenu id="s1" lifecycle={lifecycle} canPark={false} onDeleted={vi.fn()} />, { wrapper: s.wrapper })
  const trigger = screen.getByRole('button', { name: 'Session actions' })
  fireEvent.click(trigger)
  await waitFor(() => expect(screen.getByRole('switch', { name: 'Do not park' })).toBeEnabled())
  fireEvent.click(screen.getByRole('button', { name: lifecycle === 'closed' ? 'Archive' : 'Close & Archive' }))
  fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Cancel' }))
  expect(s.calls.filter(c => c.method === 'POST')).toEqual([])
  await waitFor(() => expect(trigger).toHaveFocus())
})

it.each(['active', 'closed'])('keeps archive failure visible in the %s confirmation', async lifecycle => {
  const s = routed(call => call.method === 'POST' ? json({ code: 'starting', message: 'Cannot archive now' }, 409) : json({}))
  render(<SessionMenu id="s1" lifecycle={lifecycle} canPark={false} onDeleted={vi.fn()} />, { wrapper: s.wrapper })
  fireEvent.click(screen.getByRole('button', { name: 'Session actions' }))
  await waitFor(() => expect(screen.getByRole('switch', { name: 'Do not park' })).toBeEnabled())
  const label = lifecycle === 'closed' ? 'Archive' : 'Close & Archive'
  fireEvent.click(screen.getByRole('button', { name: label }))
  const dialog = screen.getByRole('dialog')
  fireEvent.click(within(dialog).getByRole('button', { name: label }))
  expect(await within(dialog).findByRole('alert')).toHaveTextContent(lifecycle === 'closed' ? 'Could not archive session' : 'still starting')
  expect(within(dialog).getByRole('button', { name: label })).toBeEnabled()
})
