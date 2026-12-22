import { screen, within } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import { json } from '../../test-server'
import { open, PERSONAL, WORK } from './hats-harness'
import type { UsageAccounts } from '../../generated/protocol'

const at = (hours: number) => new Date(Date.now() + hours * 3600_000).toISOString()
const USAGE: UsageAccounts = {
  accounts: [
    { id: 'claude:robot@example.com', agent: 'claude', account: { label: 'Claude Team', email: 'robot@example.com', plan: 'team' }, pools: [
      { pool_id: 'plan', label: 'Plan usage', meters: [{ meter_id: 'five_hour', label: '5-hour limit', used_percent: 91, window: 'PT5H', resets_at: at(2) }, { meter_id: 'seven_day', label: 'Weekly limit', used_percent: 58, window: 'P7D', resets_at: at(72) }] },
      { pool_id: 'seven_day_opus', label: 'Opus weekly', meters: [{ meter_id: 'seven_day', label: 'Weekly limit', used_percent: 74, window: 'P7D', resets_at: at(72) }] },
    ], reported_at: at(-2 / 60), hats: [{ hat_id: WORK.id, host_ids: ['host-1'] }] },
    { id: 'claude:me@example.com', agent: 'claude', account: { label: 'Claude Max', email: 'me@example.com', plan: 'max' }, pools: [
      { pool_id: 'plan', label: 'Plan usage', meters: [{ meter_id: 'five_hour', label: '5-hour limit', used_percent: 62, window: 'PT5H', resets_at: at(3) }] },
    ], reported_at: at(-4 / 60), hats: [{ hat_id: PERSONAL.id, host_ids: ['host-1'] }] },
    { id: 'codex:me@example.com', agent: 'codex', account: { label: 'ChatGPT Plus', email: 'me@example.com' }, pools: [
      { pool_id: 'codex', meters: [{ meter_id: 'primary', used_percent: 18, window: 'PT5H', resets_at: at(1) }, { meter_id: 'secondary', used_percent: 44, window: 'P7D', resets_at: at(100) }] },
    ], reported_at: at(-3), hats: [{ hat_id: PERSONAL.id, host_ids: ['host-1'] }] },
  ],
  hats: [
    { hat_id: WORK.id, host_id: 'host-1', agent: 'claude', account_id: 'claude:robot@example.com', session_id: 's1', observed_at: at(-2 / 60) },
    { hat_id: PERSONAL.id, host_id: 'host-1', agent: 'claude', account_id: 'claude:me@example.com', session_id: 's2', observed_at: at(-4 / 60) },
    { hat_id: PERSONAL.id, host_id: 'host-1', agent: 'codex', account_id: 'codex:me@example.com', session_id: 's3', observed_at: at(-3) },
    { hat_id: WORK.id, host_id: 'host-2', agent: 'codex', session_id: 's4', observed_at: at(-1) },
  ],
  hosts_without_quota: ['host-1'], generated_at: at(0),
}

describe('the Usage page', () => {
  it('shows a card per account, closest to the limit first, with the meters, the hats and the table of accounts by hat', async () => {
    open('/settings/usage', { 'GET /api/usage/accounts': json(200, USAGE) })
    expect(await screen.findByRole('heading', { name: 'Usage', level: 1 })).toBeVisible()
    expect(screen.getByText('How much of each plan is used. Hats signed in to the same account share one limit. Closest to the limit first.')).toBeVisible()
    const cards = await screen.findAllByRole('region', { name: /^(Claude Team|Claude Max|ChatGPT Plus)$/ })
    expect(cards.map(c => c.getAttribute('aria-label'))).toEqual(['Claude Team', 'Claude Max', 'ChatGPT Plus'])
    const team = cards[0]
    expect(within(team).getByText('robot@example.com')).toBeVisible()
    expect(within(team).getByText('Reported 2 min ago')).toBeVisible()
    expect(within(team).getByText(/^Close to the 5-hour limit\. New work in Work may stop before /)).toBeVisible()
    expect(within(team).getAllByRole('meter').map(m => [m.getAttribute('aria-label'), m.getAttribute('aria-valuenow')])).toEqual([['5 hours', '91'], ['Week, all models', '58'], ['Week, Opus', '74']])
    expect(within(team).getAllByText(/^Resets /)).toHaveLength(3)
    expect(within(team).getByText('Work')).toBeVisible(); expect(within(team).getByText('on laptop')).toBeVisible()
    expect(within(cards[1]).queryByText(/^Close to the /)).toBeNull()
    expect(within(cards[2]).getByText('Reported 3 h ago')).toBeVisible()
    // The host runs an older version: said once, by name.
    expect(screen.getByText('laptop runs an older host and reports no limits.')).toBeVisible()
    const table = screen.getByRole('table', { name: 'Accounts by hat' })
    expect(within(table).getAllByRole('columnheader').map(h => h.textContent)).toEqual(['Hat', 'Host', 'Claude', 'Codex'])
    const rows = within(table).getAllByRole('row').slice(1).map(r => within(r).getAllByRole('cell').map(c => c.textContent))
    expect(rows).toEqual([
      ['laptop', 'Max, me@example.com', 'Plus, me@example.com'],
      ['host-2', 'No session yet', 'Not signed in'],
      ['laptop', 'Team, robot@example.com', 'No session yet'],
    ])
    expect(within(table).getAllByRole('rowheader').map(h => h.textContent)).toEqual(['Personal', 'Work', ''])
    // The rail shows the same accounts as rings.
    const rail = screen.getByRole('region', { name: 'Usage by account' })
    expect(within(rail).getAllByRole('link').map(a => a.getAttribute('aria-label'))).toEqual([
      'Claude Team, 91% of 5-hour limit used. Work',
      'Claude Max, 62% of 5-hour limit used. Personal',
      'ChatGPT Plus, 44% of weekly limit used, reported 3 h ago. Personal',
    ])
  })
  it('says so when no account has reported, and when the read fails', async () => {
    open('/settings/usage', { 'GET /api/usage/accounts': json(200, { ...USAGE, accounts: [], hats: [], hosts_without_quota: [] }) })
    expect(await screen.findByText(/^No account has reported its limits yet/)).toBeVisible()
    expect(screen.getByRole('table', { name: 'Accounts by hat' })).toBeVisible()
    expect(screen.getAllByText('No session yet')).toHaveLength(2)
    expect(screen.queryByRole('region', { name: 'Usage by account' })).toBeNull()
  })
  it('shows the error and keeps the way to try again', async () => {
    open('/settings/usage', { 'GET /api/usage/accounts': json(500, { code: 'internal', message: 'db locked' }) })
    expect(await screen.findByRole('alert')).toHaveTextContent('Usage could not be read.')
    expect(screen.getByRole('button', { name: 'Refresh' })).toBeVisible()
  })
})
