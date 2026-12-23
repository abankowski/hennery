// MCP servers (frontend spec §8, gateway spec §1, §9, redesign 2026-12
// §9): the gateway's connections, each with its state, hat and hosts, and
// the servers a host starts itself; adding one; and one server's own page
// (`McpServer`) for editing, the token, the hosts and OAuth. Creating,
// deleting, setting a token and the changes that move a token's reach need
// a fresh step-up, which the client asks for when the server refuses.
import { useEffect, useRef, useState } from 'react'
import { messageOf } from '../api/errors'
import { hats as listHats, hosts as listHosts } from '../api/manage'
import { connections as listConnections, createConnection, oauthRedirect } from '../api/mcp'
import { useClient } from '../app-client'
import ConnectionForm from '../components/ConnectionForm'
import Dialog from '../components/Dialog'
import { useMcpScope } from '../components/McpScope'
import StdioServers from '../components/StdioServers'
import { HatChip, Icon } from '../components/ui'
import type { HatItem, McpConnectionItem } from '../generated/protocol'
import { useResource } from '../hooks/useResource'
import { NEW_FORM, capped, createRequest, statusLabel, type ConnectionForm as Form } from '../lib/mcp'
import { safeColour } from '../lib/manage'
import { Text, visible } from '../lib/text'
import { Link, navigate } from '../router'
import McpServer from './settings/McpServer'
import { Callout, Group, Outcome, SettingsPage } from './settings/shared'
import '../styles/connections.css'
import '../manage.css'

/** The hat a new connection starts in: the default for new hosts, else the
 *  first one not being purged. */
function firstHat(hats: HatItem[]): string {
  const open = hats.filter((h) => !h.purging)
  return (open.find((h) => h.default_for_new_hosts) ?? open[0])?.id ?? ''
}

/** The status chip's word and tone; an OAuth server that needs a sign-in
 *  may only need one (an authorization-server outage looks the same). */
export function statusChip(c: McpConnectionItem, oauth: boolean): { word: string; tone: string } {
  if (oauth && c.oauth && c.status === 'needs_auth') return { word: 'May need sign-in', tone: 'warn' }
  if (oauth && c.oauth && c.status === 'not_connected') return { word: 'Not connected', tone: 'idle' }
  const tone = c.status === 'ok' ? 'run' : c.status === 'needs_auth' ? 'warn' : c.status === 'error' ? 'fail' : 'idle'
  return { word: statusLabel(c.status), tone }
}

export default function Mcp({ stdio = false, oauth = false, id }: { stdio?: boolean; oauth?: boolean; id?: string }) {
  const client = useClient()
  const scope = useMcpScope()
  const local = useResource(() => scope ? Promise.resolve([]) : listConnections(client), [!!scope])
  const list = scope ?? local
  const hats = useResource(() => listHats(client))
  const hosts = useResource(() => listHosts(client))
  const redirect = useResource(() => oauth ? oauthRedirect(client) : Promise.resolve(null), [oauth])
  const [adding, setAdding] = useState(false)
  const [addBusy, setAddBusy] = useState(false)
  const [addError, setAddError] = useState<string | null>(null)
  // Refs, not state: two presses in one frame both see the first.
  const creating = useRef(false)
  const addButton = useRef<HTMLButtonElement>(null)
  // The page whose title takes focus once it is shown: the list after a
  // deletion, the new server's page after a creation.
  const [focusAt, setFocusAt] = useState<string | null>(null)
  useEffect(() => {
    if (focusAt === null || (id ?? '') !== focusAt) return
    document.querySelector<HTMLElement>('.sp h1')?.focus()
    setFocusAt(null)
  }, [focusAt, id, list.data])

  // As functions of the list held, so two answers landing together both
  // stay.
  const replace = (item: McpConnectionItem) =>
    list.set((prev) => (prev ?? []).map((c) => (c.id === item.id ? item : c)))
  const refresh = scope?.refresh ?? (async () => { const rows = await listConnections(client); local.set(rows); return rows })

  const create = async (form: Form, slug: string, hatId: string) => {
    if (creating.current) return
    creating.current = true
    setAddBusy(true)
    setAddError(null)
    try {
      const item = await createConnection(client, createRequest(form, slug, hatId))
      list.set((prev) => [...(prev ?? []), item])
      // Closed meanwhile (a long wait): the list has it, and nobody is moved.
      if (!creating.current) return
      setAdding(false)
      navigate(`/settings/mcp/${encodeURIComponent(item.id)}`)
      setFocusAt(item.id)
    } catch (err) {
      setAddError(messageOf(err))
    } finally {
      creating.current = false
      setAddBusy(false)
    }
  }

  const errors = <Outcome error={list.error ?? hats.error ?? hosts.error ?? redirect.error} />

  if (id !== undefined) {
    return (
      <McpServer
        id={id}
        connection={list.data?.find((c) => c.id === id) ?? null}
        loaded={list.data !== null}
        hats={hats.data}
        hosts={hosts.data}
        oauth={oauth}
        refresh={refresh}
        waiting={scope?.waiting}
        onChanged={replace}
        // The 204 is the server saying the token is stored (gateway spec
        // §9): only `has_credential` changes, and nothing else is read back.
        onTokenSaved={() => list.set((prev) => (prev ?? []).map((c) => (c.id === id ? { ...c, has_credential: true } : c)))}
        onDeleted={() => {
          list.set((prev) => (prev ?? []).filter((c) => c.id !== id))
          navigate('/settings/mcp')
          setFocusAt('')
        }}
        errors={errors}
      />
    )
  }

  const hatOf = (hatId: string) => hats.data?.find((h) => h.id === hatId)
  const liveHosts = (hosts.data ?? []).filter((h) => !h.revoked_at)
  const unreported = (hosts.data ?? []).some((h) => !h.mcp_delivery)

  return (
    <SettingsPage
      title="MCP servers"
      lead="Tools your agents can use. A server belongs to one hat. Changes reach new and resumed sessions."
      action={<button type="button" className="btn btn-primary" ref={addButton} onClick={() => { setAddError(null); setAdding(true) }} disabled={hats.data === null}><Icon name="plus" size={16} />Add server</button>}
    >
      {errors}
      {adding && hats.data && (
        <Dialog title="Add a server" busy={addBusy} onClose={() => { creating.current = false; setAdding(false) }} returnTo={addButton.current}>
          <ConnectionForm
            oauth={oauth} redirectUri={redirect.data?.redirect_uri}
            initial={NEW_FORM}
            create={{ hats: hats.data.filter((h) => !h.purging), hatId: firstHat(hats.data) }}
            submit="Create"
            busy={addBusy}
            error={addError}
            onSubmit={create}
            onCancel={() => setAdding(false)}
          />
        </Dialog>
      )}
      <Group title="Over the network" hint="Hennery keeps the sign-in, agents never see it." label="Over the network">
        {list.data && list.data.length === 0 && <p className="sp-empty">No server yet.</p>}
        {list.data && list.data.length > 0 && (
          <ul className="hlist hlist-plain" aria-label="Servers">
            {list.data.map((c) => {
              const hat = hatOf(c.hat_id)
              const chip = statusChip(c, oauth)
              const mounted = liveHosts.filter((h) => c.mounts.includes(h.host_id)).map((h) => visible(h.name))
              const titleId = `mcp-${c.id}`
              return (
                <li key={c.id} className="mrow" aria-labelledby={titleId}>
                  <div className="hr-id">
                    <h2 id={titleId}><Text>{c.label}</Text></h2>
                    <small className="t-mono"><Text>{c.url}</Text></small>
                    {c.status_note && <small><Text>{capped(c.status_note)}</Text></small>}
                  </div>
                  <span className={`ui-status ui-status-${chip.tone}`}>{chip.word}</span>
                  <span className="mr-hat">{hat ? <HatChip colour={safeColour(hat.colour)}>{visible(hat.name)}</HatChip> : <Text>{c.hat_id}</Text>}</span>
                  <span className="mr-hosts">{mounted.length > 0 ? mounted.join(', ') : 'No host yet'}</span>
                  <Link className="btn btn-secondary btn-sm" to={`/settings/mcp/${encodeURIComponent(c.id)}`} aria-label={`Open ${visible(c.label)}`}>Open</Link>
                </li>
              )
            })}
          </ul>
        )}
      </Group>
      {unreported && <Callout kind="info">Codex may also load your own ~/.codex MCP servers.</Callout>}
      {stdio && (
        <Group title="On a host" hint="Programs a host starts itself. They apply from the next start or resume." label="On a host">
          <div className="ui-row ui-row-stack"><StdioServers enabled hosts={hosts.data} hats={hats.data} compact /></div>
        </Group>
      )}
    </SettingsPage>
  )
}
