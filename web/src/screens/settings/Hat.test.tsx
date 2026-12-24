import { screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it } from 'vitest'
import { json } from '../../test-server'
import { open, sent, stepUp } from './hats-harness'

const STEP_UP = json(403, { code: 'step_up_required', message: 'm' })
const HISTORY = '/api/hats/hat-b/history'
const group = async () => screen.findByRole('region', { name: 'Conversation history in Work' })

afterEach(() => history.replaceState(null, '', '/'))

// The hat page's "Conversation history" (redesign 2026-12 §5.1, §9).
describe('a hat’s conversation history', () => {
  it('is off by default: the switch alone, nothing deleted', async () => {
    open('/settings/hats/hat-b')
    const g = await group()
    expect(g).toHaveTextContent('How much of a long turn Hennery loads. Nothing is deleted.')
    const toggle = await within(g).findByRole('switch', { name: 'Limit entries per turn' })
    expect(toggle).not.toBeChecked()
    expect(within(g).queryByRole('group', { name: 'Entries per turn' })).toBeNull()
  })

  it('turns on with 2,000, takes a preset at once, and turns off with null', async () => {
    let saved: number | null = null
    const server = open('/settings/hats/hat-b', {
      [`PUT ${HISTORY}`]: (body: unknown) => { saved = (body as { entries_per_turn: number | null }).entries_per_turn; return json(200, { entries_per_turn: saved }) },
    })
    const g = await group()
    await userEvent.click(await within(g).findByRole('switch', { name: 'Limit entries per turn' }))
    await waitFor(() => expect(sent(server, 'PUT', HISTORY).map(s => s.body)).toEqual([{ entries_per_turn: 2000 }]))
    const seg = await within(g).findByRole('group', { name: 'Entries per turn' })
    expect(within(seg).getByRole('button', { name: '2,000' })).toHaveAttribute('aria-pressed', 'true')
    expect(within(g).getByText('An entry is a message, a tool call or a question. The newest ones always show.')).toBeInTheDocument()
    await userEvent.click(within(seg).getByRole('button', { name: '5,000' }))
    await waitFor(() => expect(sent(server, 'PUT', HISTORY).map(s => s.body)).toEqual([{ entries_per_turn: 2000 }, { entries_per_turn: 5000 }]))
    await waitFor(() => expect(within(seg).getByRole('button', { name: '5,000' })).toHaveAttribute('aria-pressed', 'true'))
    await userEvent.click(within(g).getByRole('switch', { name: 'Limit entries per turn' }))
    await waitFor(() => expect(sent(server, 'PUT', HISTORY).at(-1)?.body).toEqual({ entries_per_turn: null }))
    await waitFor(() => expect(within(g).queryByRole('group', { name: 'Entries per turn' })).toBeNull())
    expect(within(g).getByRole('switch', { name: 'Limit entries per turn' })).not.toBeChecked()
  })

  it('a number of one’s own saves when left, within 100 to 100,000, and shows a limit that is no preset as custom', async () => {
    const server = open('/settings/hats/hat-b', {
      [`GET ${HISTORY}`]: json(200, { entries_per_turn: 3000 }),
      [`PUT ${HISTORY}`]: (body: unknown) => json(200, body),
    })
    const g = await group()
    const seg = await within(g).findByRole('group', { name: 'Entries per turn' })
    expect(within(seg).getByRole('button', { name: 'Custom' })).toHaveAttribute('aria-pressed', 'true')
    const field = within(g).getByRole('spinbutton', { name: 'Custom entries per turn' })
    expect(field).toHaveValue(3000)
    await userEvent.clear(field); await userEvent.type(field, '50')
    await userEvent.tab()
    expect(within(g).getByText('A whole number from 100 to 100,000.')).toBeInTheDocument()
    expect(sent(server, 'PUT', HISTORY)).toHaveLength(0)
    await userEvent.clear(field); await userEvent.type(field, '4500{Enter}')
    await waitFor(() => expect(sent(server, 'PUT', HISTORY).map(s => s.body)).toEqual([{ entries_per_turn: 4500 }]))
    expect(within(g).queryByText('A whole number from 100 to 100,000.')).toBeNull()
    await waitFor(() => expect(within(seg).getByRole('button', { name: '1,000' })).toBeEnabled())
    // A preset again: the field goes.
    await userEvent.click(within(seg).getByRole('button', { name: '1,000' }))
    await waitFor(() => expect(sent(server, 'PUT', HISTORY).at(-1)?.body).toEqual({ entries_per_turn: 1000 }))
    await waitFor(() => expect(within(g).queryByRole('spinbutton')).toBeNull())
  })

  it('is confirmed by step-up, the same change sent again', async () => {
    const server = open('/settings/hats/hat-b', {
      [`PUT ${HISTORY}`]: [STEP_UP, json(200, { entries_per_turn: 2000 })],
    })
    const g = await group()
    await userEvent.click(await within(g).findByRole('switch', { name: 'Limit entries per turn' }))
    await stepUp()
    await waitFor(() => expect(sent(server, 'PUT', HISTORY)).toHaveLength(2))
    expect(sent(server, 'PUT', HISTORY).map(s => s.body)).toEqual([{ entries_per_turn: 2000 }, { entries_per_turn: 2000 }])
    expect(await within(g).findByRole('switch', { name: 'Limit entries per turn' })).toBeChecked()
  })

  it('says when a hat being deleted takes no limit, and keeps the saved value', async () => {
    open('/settings/hats/hat-b', {
      [`PUT ${HISTORY}`]: json(409, { code: 'hat_purging', message: 'm' }),
    })
    const g = await group()
    await userEvent.click(await within(g).findByRole('switch', { name: 'Limit entries per turn' }))
    expect(await within(g).findByRole('alert')).toHaveTextContent('This hat is being deleted. Its settings are read-only.')
    expect(within(g).getByRole('switch', { name: 'Limit entries per turn' })).not.toBeChecked()
  })
})
