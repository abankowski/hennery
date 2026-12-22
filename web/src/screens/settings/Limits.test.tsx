import { render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import Limits from './Limits'
import { Client } from '../../api/client'
import { StepUpCancelled } from '../../api/errors'
import { ClientContext } from '../../app-client'
import { json, stubServer, type Answer } from '../../test-server'

function page(routes: Record<string, Answer | Answer[]> = {}, confirm = vi.fn(async () => {})) {
  const server = stubServer({
    'GET /api/settings/idle-parking': json(200, { idle_timeout_secs: null }),
    'PUT /api/settings/idle-parking': json(200, { idle_timeout_secs: 3600 }),
    'GET /api/settings/delegation-limits': json(200, { children: 8, starts_per_operator_epoch: 32, automatic_wakes_per_operator_epoch: 20 }),
    'PATCH /api/settings/delegation-limits': json(200, { children: 4, starts_per_operator_epoch: 32, automatic_wakes_per_operator_epoch: 20 }),
    ...routes,
  })
  const client = new Client({ fetch: server.fetch, here: () => ({ pathname: '/settings/limits', search: '' }), navigate: vi.fn(), stepUp: confirm })
  const { unmount } = render(<ClientContext.Provider value={client}><Limits /></ClientContext.Provider>)
  return { server, confirm, unmount }
}

describe('the Session limits page', () => {
  it('saves the idle choice as it changes and shows the value read back', async () => {
    const { server } = page()
    const select = await screen.findByRole('combobox', { name: 'Park idle sessions' })
    expect(select).toHaveValue('host')
    await userEvent.selectOptions(select, '3600')
    await waitFor(() => expect(server.sent.find(row => row.method === 'PUT')?.body).toEqual({ idle_timeout_secs: 3600 }))
    expect(await screen.findByRole('status')).toHaveTextContent('Parking settings saved.')
    expect(select).toHaveValue('3600')
  })
  it('shows a saved value none of the presets has as custom minutes, and one of odd seconds as it is', async () => {
    const { server, unmount } = page({ 'GET /api/settings/idle-parking': json(200, { idle_timeout_secs: 600 }) })
    expect(await screen.findByRole('combobox', { name: 'Park idle sessions' })).toHaveValue('custom')
    expect(screen.getByRole('spinbutton', { name: 'Minutes idle before parking' })).toHaveValue(10)
    expect(screen.getByRole('button', { name: 'Save minutes' })).toBeDisabled()
    unmount()
    page({ 'GET /api/settings/idle-parking': json(200, { idle_timeout_secs: 90 }) })
    expect(await screen.findByRole('option', { name: 'After 90 seconds' })).toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: 'Park idle sessions' })).toHaveValue('90')
    expect(screen.queryByRole('spinbutton', { name: 'Minutes idle before parking' })).toBeNull()
    expect(server.sent.filter(row => row.method === 'PUT')).toEqual([])
  })
  it('saves custom minutes on request and shows what the collector read back', async () => {
    const { server } = page({ 'PUT /api/settings/idle-parking': json(200, { idle_timeout_secs: 2700 }) })
    const select = await screen.findByRole('combobox', { name: 'Park idle sessions' })
    await userEvent.selectOptions(select, 'custom')
    expect(server.sent.filter(row => row.method === 'PUT')).toEqual([])
    const minutes = screen.getByRole('spinbutton', { name: 'Minutes idle before parking' })
    await userEvent.type(minutes, '45')
    expect(server.sent.filter(row => row.method === 'PUT')).toEqual([])
    await userEvent.click(screen.getByRole('button', { name: 'Save minutes' }))
    await waitFor(() => expect(server.sent.filter(row => row.method === 'PUT').map(row => row.body)).toEqual([{ idle_timeout_secs: 2700 }]))
    expect(await screen.findByRole('status')).toHaveTextContent('Parking settings saved.')
    expect(select).toHaveValue('custom'); expect(minutes).toHaveValue(45)
  })
  it.each(['', '0', '-1', '1.5'])('does not save custom minutes of “%s”', async value => {
    const { server } = page()
    await userEvent.selectOptions(await screen.findByRole('combobox', { name: 'Park idle sessions' }), 'custom')
    const minutes = screen.getByRole('spinbutton', { name: 'Minutes idle before parking' })
    if (value) await userEvent.type(minutes, value)
    expect(screen.getByRole('button', { name: 'Save minutes' })).toBeDisabled()
    expect(server.sent.filter(row => row.method === 'PUT')).toEqual([])
  })
  it('keeps the typed minutes after a refused save', async () => {
    page({ 'PUT /api/settings/idle-parking': json(500, { code: 'internal', message: 'Disk full' }) })
    await userEvent.selectOptions(await screen.findByRole('combobox', { name: 'Park idle sessions' }), 'custom')
    await userEvent.type(screen.getByRole('spinbutton', { name: 'Minutes idle before parking' }), '45')
    await userEvent.click(screen.getByRole('button', { name: 'Save minutes' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('Parking settings could not be saved. Disk full')
    expect(screen.getByRole('spinbutton', { name: 'Minutes idle before parking' })).toHaveValue(45)
    expect(screen.getByRole('button', { name: 'Save minutes' })).toBeEnabled()
    expect(screen.queryByRole('status')).toBeNull()
  })
  it('saves the child limits together after a confirmation, no step-up in the write', async () => {
    const { server, confirm } = page()
    const form = await screen.findByRole('form', { name: 'Child sessions' })
    const field = within(form).getByLabelText('Open at once, per parent')
    expect(within(form).getByRole('button', { name: 'Save' })).toBeDisabled()
    await userEvent.clear(field); await userEvent.type(field, '4')
    await userEvent.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(server.sent.filter(row => row.method === 'PATCH')).toHaveLength(1))
    expect(confirm).toHaveBeenCalledTimes(1)
    expect(server.sent.find(row => row.method === 'PATCH')?.body).toEqual({ children: 4, starts_per_operator_epoch: 32, automatic_wakes_per_operator_epoch: 20 })
    expect(await within(form).findByRole('status')).toHaveTextContent('Child limits saved.')
    expect(within(form).getByRole('button', { name: 'Save' })).toBeDisabled()
  })
  it('refuses a value outside 1 to 64 and says why', async () => {
    const { server } = page()
    const form = await screen.findByRole('form', { name: 'Child sessions' })
    const field = within(form).getByLabelText('Started per message from you')
    await userEvent.clear(field); await userEvent.type(field, '65')
    expect(within(form).getByText('Each limit must be a whole number from 1 to 64.')).toBeVisible()
    expect(within(form).getByRole('button', { name: 'Save' })).toBeDisabled()
    expect(server.sent.filter(row => row.method === 'PATCH')).toEqual([])
  })
  it('keeps the typed values when the confirmation is cancelled', async () => {
    const { server } = page({}, vi.fn(async () => { throw new StepUpCancelled() }))
    const form = await screen.findByRole('form', { name: 'Child sessions' })
    const field = within(form).getByLabelText('Times children can wake their parent')
    await userEvent.clear(field); await userEvent.type(field, '5')
    await userEvent.click(within(form).getByRole('button', { name: 'Save' }))
    expect(await within(form).findByRole('alert')).toHaveTextContent('Save cancelled.')
    expect(field).toHaveValue(5)
    expect(server.sent.filter(row => row.method === 'PATCH')).toEqual([])
  })
  it('shows a failed idle save as an error and keeps the saved choice', async () => {
    page({ 'PUT /api/settings/idle-parking': json(500, { code: 'internal', message: 'Disk full' }) })
    const select = await screen.findByRole('combobox', { name: 'Park idle sessions' })
    await userEvent.selectOptions(select, '3600')
    expect(await screen.findByRole('alert')).toHaveTextContent('Parking settings could not be saved. Disk full')
    expect(select).toHaveValue('host'); expect(select).toBeEnabled()
    expect(screen.queryByRole('status')).toBeNull()
  })
  it('keeps the polite validation region in the page as its text comes and goes', async () => {
    page()
    const form = await screen.findByRole('form', { name: 'Child sessions' })
    const region = form.querySelector('[aria-live="polite"]')!
    expect(region).toBeInTheDocument(); expect(region).toBeEmptyDOMElement()
    const field = within(form).getByLabelText('Open at once, per parent')
    await userEvent.clear(field); await userEvent.type(field, '0')
    expect(form.querySelector('[aria-live="polite"]')).toBe(region)
    expect(region).toHaveTextContent('Each limit must be a whole number from 1 to 64.')
    expect(region).not.toHaveAttribute('role', 'alert')
    await userEvent.clear(field); await userEvent.type(field, '3')
    expect(form.querySelector('[aria-live="polite"]')).toBe(region); expect(region).toBeEmptyDOMElement()
  })
  it('keeps the typed values after a refusal and allows another try without claiming success', async () => {
    const { server, confirm } = page({ 'PATCH /api/settings/delegation-limits': json(500, { code: 'internal', message: 'Disk full' }) })
    const form = await screen.findByRole('form', { name: 'Child sessions' })
    const field = within(form).getByLabelText('Open at once, per parent')
    await userEvent.clear(field); await userEvent.type(field, '2')
    await userEvent.click(within(form).getByRole('button', { name: 'Save' }))
    expect(await within(form).findByRole('alert')).toHaveTextContent('Child limits could not be saved. Disk full')
    expect(field).toHaveValue(2); expect(within(form).getByRole('button', { name: 'Save' })).toBeEnabled()
    expect(confirm).toHaveBeenCalledTimes(1); expect(server.sent.filter(row => row.method === 'PATCH')).toHaveLength(1)
    expect(within(form).queryByRole('status')).toBeNull()
  })
  it('locks every field while a save is pending and shows the values the collector answered', async () => {
    let finish!: (response: Response) => void
    page({ 'PATCH /api/settings/delegation-limits': () => new Promise<Response>(resolve => { finish = resolve }) })
    const form = await screen.findByRole('form', { name: 'Child sessions' })
    const field = within(form).getByLabelText('Open at once, per parent')
    await userEvent.clear(field); await userEvent.type(field, '2')
    await userEvent.click(within(form).getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(finish).toBeTypeOf('function'))
    for (const input of within(form).getAllByRole('spinbutton')) expect(input).toBeDisabled()
    finish(json(200, { children: 4, starts_per_operator_epoch: 32, automatic_wakes_per_operator_epoch: 20 }))
    await waitFor(() => expect(field).toHaveValue(4))
    expect(field).toBeEnabled()
    expect(within(form).getByRole('status')).toHaveTextContent('Child limits saved.')
  })
  it('does not show the defaults as saved after a failed read, and reads again on request', async () => {
    page({ 'GET /api/settings/delegation-limits': [json(500, { code: 'internal', message: 'Temporarily unavailable' }), json(200, { children: 8, starts_per_operator_epoch: 32, automatic_wakes_per_operator_epoch: 20 })] })
    expect(await screen.findByText('Child limits could not be read')).toBeVisible()
    expect(screen.queryByRole('spinbutton')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Retry delegation limits' }))
    expect(await screen.findByLabelText('Open at once, per parent')).toHaveValue(8)
  })
  it('resets to the defaults, which then need saving', async () => {
    page({ 'GET /api/settings/delegation-limits': json(200, { children: 2, starts_per_operator_epoch: 3, automatic_wakes_per_operator_epoch: 4 }) })
    const form = await screen.findByRole('form', { name: 'Child sessions' })
    await userEvent.click(within(form).getByRole('button', { name: 'Reset to defaults' }))
    expect(within(form).getByLabelText('Open at once, per parent')).toHaveValue(8)
    expect(within(form).getByRole('button', { name: 'Save' })).toBeEnabled()
  })
})
