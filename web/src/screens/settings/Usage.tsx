// Usage (redesign 2026-12 §8, `Usage`): how much of each plan is used, one
// card per account with its meters and reset times, closest to the limit
// first; then which account each hat uses on each host, read from the last
// session of each. The numbers are the provider's own readings.
import { accountUsage } from '../../api/usage'
import { useClient } from '../../app-client'
import { useSessionScope } from '../../components/SessionScope'
import { Button, HatChip } from '../../components/ui'
import type { AccountUsage, HatAccount, HatItem, HostItem, UsageAccounts } from '../../generated/protocol'
import { useResource } from '../../hooks/useResource'
import { accountTitle, agentName, meters, planWord, reportedAgo, resetWhen, warning } from '../../lib/accountUsage'
import { safeColour } from '../../lib/manage'
import { Text, visible } from '../../lib/text'
import { Callout, SettingsPage } from './shared'
import '../../styles/account-usage.css'

const LEAD = 'How much of each plan is used. Hats signed in to the same account share one limit. Closest to the limit first.'

export default function Usage({ now = Date.now() }: { now?: number }) {
  const client = useClient(), scope = useSessionScope()
  const usage = useResource(() => accountUsage(client), [client])
  const hats = scope?.hats ?? null, hosts = scope?.hosts ?? null
  const hostName = (id: string) => visible(hosts?.find(h => h.host_id === id)?.name ?? id)
  const hatOf = (id: string) => hats?.find(h => h.id === id)
  return <SettingsPage title="Usage" lead={LEAD} action={<Button small variant="ghost" onClick={usage.reload}>Refresh</Button>}>
    {usage.error && <Callout kind="fail" role="alert"><Text>{`Usage could not be read. ${usage.error}`}</Text></Callout>}
    {!usage.data && !usage.error && <p role="status">Loading usage…</p>}
    {usage.data && <Accounts usage={usage.data} hats={hats} hosts={hosts} hostName={hostName} hatOf={hatOf} now={now} />}
  </SettingsPage>
}

function Accounts({ usage, hats, hosts, hostName, hatOf, now }: { usage: UsageAccounts; hats: HatItem[] | null; hosts: HostItem[] | null; hostName: (id: string) => string; hatOf: (id: string) => HatItem | undefined; now: number }) {
  const older = usage.hosts_without_quota.filter(id => hosts?.some(h => h.host_id === id && h.connected) ?? true).map(hostName)
  return <>
    {usage.accounts.length === 0 && <Callout>No account has reported its limits yet. They appear after a session's first turn on a host that reports them.</Callout>}
    {usage.accounts.map(account => <Card key={account.id} account={account} hatOf={hatOf} hostName={hostName} now={now} />)}
    {older.length > 0 && <Callout>{older.length === 1 ? `${older[0]} runs an older host and reports no limits.` : `${older.slice(0, -1).join(', ')} and ${older[older.length - 1]} run older hosts and report no limits.`}</Callout>}
    <HatTable usage={usage} hats={hats} hostName={hostName} />
  </>
}

function Card({ account, hatOf, hostName, now }: { account: AccountUsage; hatOf: (id: string) => HatItem | undefined; hostName: (id: string) => string; now: number }) {
  const title = accountTitle(account)
  const rows = meters(account, now)
  const names = account.hats.map(h => visible(hatOf(h.hat_id)?.name ?? 'Unknown hat'))
  const warn = warning(account, names, now)
  return <section className="ui-group use-card" aria-label={title}>
    <div className="use-card-h"><h2>{title}{account.account.email && <small>{account.account.email}</small>}</h2><span>Reported {reportedAgo(account.reported_at, now)}</span></div>
    {warn && <Callout kind="fail">{warn}</Callout>}
    {rows.length === 0 && <p className="use-none">No limit read yet. The first one comes with the next turn.</p>}
    {rows.length > 0 && <div className="use-grid">{rows.map(m => {
      const pct = Math.round(m.percent ?? 0), when = resetWhen(m.resetsAt, now)
      if (m.renewed) return <span key={`${m.pool.pool_id}/${m.meter.meter_id}`} className="use-m">
        <span className="use-l"><span>{m.name}</span><span className="use-v use-none">Renewed</span></span>
        <span className="meter none" aria-hidden="true"><span /></span>
        <span className="use-r">The limit renewed. No new report yet.</span>
      </span>
      return <span key={`${m.pool.pool_id}/${m.meter.meter_id}`} className="use-m">
        <span className="use-l"><span>{m.name}</span><span className={`use-v l${m.level}`}>{m.exceeded ? 'Limit reached' : `${pct}%`}</span></span>
        <span className={`meter l${m.level}`} role="meter" aria-label={m.name} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.min(100, pct)}><span style={{ width: `${Math.min(100, pct)}%` }} /></span>
        {when && <span className="use-r">{m.exceeded ? 'Works again' : 'Resets'} {when}</span>}
      </span>
    })}</div>}
    {account.hats.length > 0 && <div className="use-hats-foot">{account.hats.map(h => { const hat = hatOf(h.hat_id); return <span key={h.hat_id} className="ui-row-desc"><HatChip colour={safeColour(hat?.colour ?? '')}>{visible(hat?.name ?? 'Unknown hat')}</HatChip><span>on {h.host_ids.map(hostName).join(', ')}</span></span> })}</div>}
  </section>
}

/** Which account each hat uses on each host, a column per agent. */
function HatTable({ usage, hats, hostName }: { usage: UsageAccounts; hats: HatItem[] | null; hostName: (id: string) => string }) {
  const agents = [...new Set(['claude', 'codex', ...usage.hats.map(h => h.agent)])].filter(a => a === 'claude' || a === 'codex' || usage.hats.some(h => h.agent === a))
  const account = (id: string | undefined) => usage.accounts.find(a => a.id === id)
  const cell = (row: HatAccount | undefined) => {
    const a = row ? account(row.account_id) : undefined
    if (!row) return <span className="use-none">No session yet</span>
    if (!a) return <span className="use-none">Not signed in</span>
    return a.account.email ? `${planWord(a)}, ${a.account.email}` : planWord(a)
  }
  const hatRows = (hats ?? []).map(hat => ({ hat, hosts: [...new Set(usage.hats.filter(r => r.hat_id === hat.id).map(r => r.host_id))].sort((a, b) => hostName(a).localeCompare(hostName(b))) }))
  return <section className="use-table-sec" aria-labelledby="use-table-h">
    <div className="ui-group-head"><h2 id="use-table-h">Which account each hat uses</h2><p>Read from the last session of each hat on each host. To change it, sign in to another account on that host.</p></div>
    <div className="use-table-wrap"><table className="tbl" aria-label="Accounts by hat">
      <thead><tr><th scope="col">Hat</th><th scope="col">Host</th>{agents.map(a => <th key={a} scope="col">{agentName(a)}</th>)}</tr></thead>
      <tbody>{hatRows.flatMap(({ hat, hosts }) => hosts.length === 0
        ? [<tr key={hat.id}><th scope="row"><HatChip colour={safeColour(hat.colour)}>{visible(hat.name)}</HatChip></th><td className="use-none" colSpan={agents.length + 1}>No session yet</td></tr>]
        : hosts.map((host, i) => <tr key={`${hat.id}/${host}`}><th scope="row">{i === 0 && <HatChip colour={safeColour(hat.colour)}>{visible(hat.name)}</HatChip>}</th><td>{hostName(host)}</td>{agents.map(a => <td key={a}>{cell(usage.hats.find(r => r.hat_id === hat.id && r.host_id === host && r.agent === a))}</td>)}</tr>))}</tbody>
    </table></div>
  </section>
}
