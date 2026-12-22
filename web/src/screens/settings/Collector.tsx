// Collector (redesign 2026-12 §9, `SettingsCollector`): the server that
// runs this Hennery: its address and version, what it stores, the contact
// the push services may write to, and the agent transcripts hosts still
// have to remove after a session was deleted.
import { useContext, useState } from 'react'
import { saveContact } from '../../api/device'
import { messageOf } from '../../api/errors'
import { settings } from '../../api/manage'
import { useClient } from '../../app-client'
import { CollectorVersionContext } from '../../components/VersionInfo'
import { Button } from '../../components/ui'
import type { AttachmentUsage, HostRemovalItem, RemovalState } from '../../generated/protocol'
import { useResource } from '../../hooks/useResource'
import { Text } from '../../lib/text'
import { Group, Outcome, Row, SettingsPage } from './shared'

const REMOVAL: Record<RemovalState, string> = {
  removed: 'Transcript removed', partial: 'Transcript removed in part', none: 'No agent transcript record', pending: 'Transcript removal unconfirmed',
}
const megabytes = (bytes: number) => bytes < 1048576 ? `${Math.max(1, Math.round(bytes / 1024))} kB` : `${Math.round(bytes / 1048576)} MB`

export default function Collector({ push, sessions }: { push: boolean; sessions: boolean }) {
  const client = useClient(), version = useContext(CollectorVersionContext)
  const config = useResource(() => settings(client), [client])
  const usage = useResource(() => sessions ? client.request<AttachmentUsage>('GET', '/api/settings/attachments') : Promise.resolve(null), [client, sessions])
  const removals = useResource(() => sessions ? client.request<HostRemovalItem[]>('GET', '/api/settings/host-removals') : Promise.resolve(null), [client, sessions])
  return <SettingsPage title="Collector" lead="The server that runs this Hennery. You rarely need to change anything here.">
    <Group title="Server">
      <Row title="Address" hint={<>Changing it signs everyone out and can remove passkeys. Run <code>hennery admin reset-public-url</code>.</>}>
        {config.error ? <Button small variant="ghost" onClick={config.reload}>Retry collector</Button> : <span className="sp-value sp-mono">{config.data ? <Text>{config.data.public_url}</Text> : 'Loading…'}</span>}
      </Row>
      <Row title="Version"><span className="sp-value">{version?.collector_version ? <Text>{version.collector_version}</Text> : 'Not reported'}</span></Row>
      {sessions && <Row title="Stored images">{usage.error ? <Button small variant="ghost" onClick={usage.reload}>Retry usage</Button> : <span className="sp-value">{usage.data ? `${usage.data.count} file${usage.data.count === 1 ? '' : 's'}, ${megabytes(usage.data.bytes)}` : 'Loading…'}</span>}</Row>}
    </Group>
    {config.error && <p className="form-error" role="alert"><Text>{config.error}</Text></p>}
    {push && config.data && <Contact saved={config.data.contact ?? ''} />}
    {sessions && <Group title="Transcript cleanup on hosts" label="Transcript cleanup on hosts">
      {removals.error && <Row title="Cleanup status could not be read"><Button small variant="ghost" onClick={removals.reload}>Retry cleanup</Button></Row>}
      {!removals.data && !removals.error && <Row title="Loading cleanup status…" />}
      {removals.data?.length === 0 && <div className="sp-empty"><h3>Nothing to clean up</h3><p>When you delete a session, its files on the host are listed here until they are gone.</p></div>}
      {removals.data?.map(row => <Row key={row.id} title={<><Text>{row.agent}</Text>: {row.state === 'pending' ? 'Waiting for the host to retry' : row.last_result ? REMOVAL[row.last_result.state] : 'No cleanup result reported'}</>} hint={`${row.attempts} attempts · ${row.last_result ? `${row.last_result.remaining.reduce((sum, item) => sum + item.count, 0)} entries reported remaining` : 'No cleanup result reported yet'}`} />)}
    </Group>}
  </SettingsPage>
}

function Contact({ saved }: { saved: string }) {
  const client = useClient()
  const [contact, setContact] = useState(saved), [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null), [notice, setNotice] = useState<string | null>(null)
  return <Group title="Contact for push services" hint="Apple, Google and Mozilla use it if your notifications cause a problem." label="Contact for push services">
    <form className="sp-row-form" onSubmit={e => { e.preventDefault(); setBusy(true); setError(null); setNotice(null); void saveContact(client, contact).then(value => { setContact(value.contact ?? ''); setNotice('Contact saved.') }).catch(err => setError(messageOf(err))).finally(() => setBusy(false)) }}>
      <input className="text-input" aria-label="Push contact" placeholder="mailto:you@example.com" disabled={busy} value={contact} onChange={e => setContact(e.target.value)} />
      <Button type="submit" disabled={busy}>Save</Button>
    </form>
    {(error || notice) && <div className="ui-row"><Outcome error={error} notice={notice} /></div>}
  </Group>
}
