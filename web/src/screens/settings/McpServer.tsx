// One MCP server (redesign 2026-12 `McpOpen`): where it works (its hat and
// the hosts it is mounted on), what agents may use of it, its connection
// facts, its token or OAuth sign-in and the gateway's report; editing and
// deleting it. The behaviour is the card's of before: a change that moves a
// token's reach is confirmed first, every write that needs a step-up is
// asked for when the server refuses.
import { useRef, useState, type ReactNode } from 'react'
import { messageOf } from '../../api/errors'
import { deleteConnection, updateConnection } from '../../api/mcp'
import { useClient } from '../../app-client'
import ConfirmDialog from '../../components/ConfirmDialog'
import ConnectionForm from '../../components/ConnectionForm'
import Dialog from '../../components/Dialog'
import McpStatus from '../../components/McpStatus'
import Mounts from '../../components/Mounts'
import OauthClientForm from '../../components/OauthClientForm'
import OauthConnect from '../../components/OauthConnect'
import TokenForm from '../../components/TokenForm'
import { HatChip } from '../../components/ui'
import type { HatItem, HostItem, McpConnectionItem, UpdateMcpConnectionRequest } from '../../generated/protocol'
import { safeColour, whenLabel } from '../../lib/manage'
import { capped, changeOf, dropsToken, formOf, kindLabel, serverName, type ConnectionForm as Form } from '../../lib/mcp'
import { Text, visible } from '../../lib/text'
import { statusChip } from '../Mcp'
import { Callout, Group, Row, SettingsPage, SwitchRow } from './shared'

type Pending =
  | { kind: 'delete' }
  | { kind: 'drop_token'; change: UpdateMcpConnectionRequest }

interface Props {
  id: string
  /** `null` while the list loads, or when no server has this id. */
  connection: McpConnectionItem | null
  loaded: boolean
  hats: HatItem[] | null
  hosts: HostItem[] | null
  oauth: boolean
  refresh: () => Promise<McpConnectionItem[]>
  waiting?: (id: string, active: boolean) => void
  onChanged: (connection: McpConnectionItem) => void
  /** The token was stored: only `has_credential` changes, on the list as
   *  it is then, so a mount saved meanwhile is never undone. */
  onTokenSaved: () => void
  onDeleted: () => void
  errors: ReactNode
}

const CRUMB = { to: '/settings/mcp', label: 'MCP servers' }

export default function McpServer({ connection: c, loaded, hats, hosts, oauth, refresh, waiting, onChanged, onTokenSaved, onDeleted, errors }: Props) {
  const client = useClient()
  const [clientRevision, setClientRevision] = useState(0)
  // The connection as its form opened: a change is what the form changed
  // of it, so an answer folded in meanwhile (a mount) cannot make a stale
  // field look changed.
  const [editing, setEditing] = useState<McpConnectionItem | null>(null)
  const updating = useRef(false)
  const [editBusy, setEditBusy] = useState(false)
  const [editError, setEditError] = useState<string | null>(null)
  const [pending, setPending] = useState<Pending | null>(null)
  const editButton = useRef<HTMLButtonElement>(null)

  if (!c) {
    return (
      <SettingsPage title={loaded ? 'No such server' : 'MCP server'} crumb={{ ...CRUMB, here: loaded ? 'Not found' : '…' }}>
        {errors}
        {loaded ? <p className="sp-empty">This server is gone, or the address is wrong.</p> : <p role="status">Reading…</p>}
      </SettingsPage>
    )
  }

  const hat = hats?.find((h) => h.id === c.hat_id)
  const hatName = hat?.name
  const chip = statusChip(c, oauth)
  const tools = c.tool_allowlist === null ? 'Every tool' : c.tool_allowlist.length === 0 ? 'None' : `${c.tool_allowlist.length} allowed: ${c.tool_allowlist.join(', ')}`

  const update = async (change: UpdateMcpConnectionRequest) => {
    if (updating.current) return
    updating.current = true
    setEditBusy(true)
    setEditError(null)
    try {
      onChanged(await updateConnection(client, c.id, change))
      setEditing(null)
    } catch (err) {
      setEditError(messageOf(err))
    } finally {
      updating.current = false
      setEditBusy(false)
    }
  }
  const save = (form: Form, base: McpConnectionItem) => {
    const change = changeOf(base, form)
    if (Object.keys(change).length === 0) { setEditing(null); return }
    // The server deletes the token with another kind or origin: say so
    // first, when there is one to lose.
    if ((c.has_credential || c.oauth?.client_id) && dropsToken(c, change)) setPending({ kind: 'drop_token', change })
    else void update(change)
  }

  return (
    <SettingsPage
      label={visible(c.label)}
      className="mcp-server"
      crumb={{ ...CRUMB, here: visible(c.label) }}
      title={<Text>{c.label}</Text>}
      lead={<>Belongs to <Text>{hatName ?? c.hat_id}</Text>.</>}
    >
      {errors}
      {c.status === 'needs_auth' && c.cred_kind === 'static' && <Callout kind="warn">The server refused the token: set a new one below.</Callout>}
      {c.status === 'needs_auth' && c.cred_kind === 'none' && <Callout kind="warn">The server asks for credentials: edit the connection to send a token.</Callout>}
      {c.status === 'needs_auth' && c.oauth && <Callout kind="warn">The sign-in ended, or the vendor could not be reached. Agents get an error until you sign in again below.</Callout>}
      {c.status === 'error' && <Callout kind="fail">The gateway's last call failed{c.status_note ? <>: <Text>{capped(c.status_note)}</Text></> : '.'}</Callout>}
      <Group title="Where it works">
        <Row title="Hat" hint="Cannot be changed. Add the server again for another hat.">
          {hat ? <HatChip colour={safeColour(hat.colour)}>{visible(hat.name)}</HatChip> : <Text>{c.hat_id}</Text>}
        </Row>
        <div className="ui-row mcp-hosts">
          <div className="ui-row-text"><span className="ui-row-title">Hosts</span><span className="ui-row-desc">Sessions of <Text>{hatName ?? c.hat_id}</Text> on these hosts get it.</span></div>
          <Mounts hat={hat} connection={c} hosts={hosts} onChanged={onChanged} compact />
        </div>
      </Group>
      <Group title="What agents may use">
        <Row title="Tools" hint={<Text>{tools}</Text>}><button type="button" className="btn btn-secondary btn-sm" onClick={() => { if (updating.current) return; setEditError(null); setEditing(c) }}>Choose tools</button></Row>
        <SwitchRow title="Internal network" hint="Lets this server be an address in your own network, and plain http to it." checked={c.internal_network} disabled={editBusy} onChange={(on) => void update({ internal_network: on })} />
      </Group>
      <Group title="Connection" foot={<><button type="button" className="btn btn-danger" onClick={() => setPending({ kind: 'delete' })}>Delete server</button><button type="button" className="btn btn-secondary" ref={editButton} onClick={() => { if (updating.current) return; setEditError(null); setEditing(c) }}>Edit</button></>}>
        <dl className="fx">
          <div><dt>Address</dt><dd><Text className="mono">{c.url}</Text></dd></div>
          <div><dt>Agents see it as</dt><dd><Text className="mono">{serverName(c.slug)}</Text></dd></div>
          <div><dt>Checked</dt><dd>{c.checked_at ? whenLabel(c.checked_at) : 'Never checked'}</dd></div>
          <div><dt>Status</dt><dd><span className={`ui-status ui-status-${chip.tone}`}>{chip.word}</span></dd></div>
          <div><dt>Authentication</dt><dd>{c.cred_kind === 'static' ? <>Token in <Text className="mono">{c.static_header}</Text>{c.static_prefix !== '' && <> after <Text className="mono">{JSON.stringify(c.static_prefix)}</Text></>}</> : kindLabel(c.cred_kind)}</dd></div>
          {c.cred_kind === 'static' && <div><dt>Token</dt><dd>{c.has_credential ? 'Set' : 'Not set yet'}</dd></div>}
          {c.account_label && <div><dt>Signed in as</dt><dd><Text>{capped(c.account_label)}</Text></dd></div>}
          {c.status_note && c.status !== 'error' && <div><dt>Gateway note</dt><dd><Text>{capped(c.status_note)}</Text></dd></div>}
        </dl>
      </Group>
      {c.cred_kind === 'static' && (
        <Group title="Access token" hint="Write-only: stored on the collector, never shown again.">
          <div className="ui-row ui-row-stack"><TokenForm connection={c} hatName={hatName} onSaved={onTokenSaved} /></div>
        </Group>
      )}
      {oauth && (c.cred_kind === 'oauth_client' || c.cred_kind === 'oauth_dcr') && (
        <Group title="Sign-in" hint="Hennery keeps the grant. Agents never see it.">
          <div className="ui-row ui-row-stack">
            {c.cred_kind === 'oauth_client' && <OauthClientForm connection={c} onChanged={(item) => { setClientRevision((n) => n + 1); onChanged(item) }} />}
            <OauthConnect key={clientRevision} connection={c} refresh={refresh} waiting={waiting} />
          </div>
        </Group>
      )}
      {oauth && (
        <Group title="Gateway report">
          <div className="ui-row ui-row-stack"><McpStatus connection={c} onChanged={onChanged} /></div>
        </Group>
      )}
      {editing && (
        <Dialog title="Edit server" busy={editBusy} onClose={() => { updating.current = false; setEditing(null) }} returnTo={editButton.current}>
          <ConnectionForm
            oauth={oauth} redirectUri={c.oauth?.redirect_uri}
            initial={formOf(editing)}
            submit="Save"
            busy={editBusy}
            error={editError}
            onSubmit={(form) => save(form, editing)}
            onCancel={() => setEditing(null)}
          />
        </Dialog>
      )}
      {pending?.kind === 'delete' && (
        <ConfirmDialog
          title={`Delete ${visible(c.label)}?`}
          confirm="Delete"
          danger
          action={async () => { await deleteConnection(client, c.id); onDeleted() }}
          onClose={() => setPending(null)}
          returnFocus={() => editButton.current}
        >
          <p>
            It goes, with {c.oauth ? 'its OAuth grant, client settings and hosts' : 'its token and its hosts'}. Sessions using{' '}
            <code><Text>{serverName(c.slug)}</Text></code> are refused from now on. A new server needs its token set again.
          </p>
        </ConfirmDialog>
      )}
      {pending?.kind === 'drop_token' && (
        <ConfirmDialog
          title="Delete the stored token?"
          confirm="Save and delete the token"
          danger
          action={async () => { onChanged(await updateConnection(client, c.id, pending.change)); setEditing(null) }}
          onClose={() => setPending(null)}
          returnFocus={() => editButton.current}
        >
          {c.oauth && <p>This also deletes the OAuth grant and vendor client settings. Connect and enter client settings again afterwards.</p>}
          <p>Another server address or another kind of sign-in deletes the token stored for <Text>{c.label}</Text>. Set one again afterwards.</p>
        </ConfirmDialog>
      )}
    </SettingsPage>
  )
}
