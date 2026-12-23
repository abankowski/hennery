// Work (redesign 2026-12 §7): a list of tickets beside the open ticket. The
// rail's hat switch scopes the list ('' is every hat, read across hats); a
// link may name a ticket's hat. A phone shows the list, or the ticket, as a
// page of its own with the hat switch on the list page. Project rules are a
// page; New ticket, Add source and New source are dialogs over the list.
import { useEffect, useRef } from 'react'
import { useClient } from '../../app-client'
import { listTicketsAcross, workApi, workLink, type Ticket, type WorkRule } from '../../api/work'
import type { HatItem } from '../../generated/protocol'
import { useSessionScope } from '../../components/SessionScope'
import { Button, Icon } from '../../components/ui'
import { useMediaQuery } from '../../hooks/useMediaQuery'
import { useResource } from '../../hooks/useResource'
import { Link, navigate, useLocation } from '../../router'
import { TicketDetail, TicketDialog } from './Ticket'
import { ProjectRules, SourceDialog } from './Rules'
import WorkList from './WorkList'
import '../../styles/work.css'

export default function Work() {
  const scope = useSessionScope()
  const { search } = useLocation()
  const params = new URLSearchParams(search)
  const hats = scope?.hats
  const railHat = scope?.hat ?? ''
  const hatParam = params.get('hat')
  // A new hat in the rail closes what a link opened in another hat.
  const lastRail = useRef(railHat)
  useEffect(() => {
    if (lastRail.current === railHat) return
    lastRail.current = railHat
    if (hatParam || params.get('ticket') || params.get('view')) navigate('/work')
  })
  if (!hats) return <p className="list-note" role="status">Loading hats…</p>
  if (hats.length === 0)
    return (
      <section className="wk-page"><div className="empty"><span className="gone-i"><Icon name="rectangle-stack" size={22} /></span><h2>No hats yet</h2><p>Work keeps tickets per hat. Add a hat in Settings first.</p></div></section>
    )
  const named = hatParam ? hats.find((h) => h.id === hatParam) : undefined
  if (hatParam && !named)
    return (
      <section className="wk-page">
        <div className="empty"><span className="gone-i"><Icon name="rectangle-stack" size={22} /></span><h2>That hat is not available</h2><p role="status">Choose one of your hats to see its tickets.</p>
          <div className="gone-a">{hats.map((h) => <Link key={h.id} className="btn btn-secondary" to={workLink(h.id)}>{h.name}</Link>)}</div></div>
      </section>
    )
  // Writes without a hat in the rail or the link go to the default hat.
  const writeHat = named ?? hats.find((h) => h.id === railHat) ?? hats.find((h) => h.default_for_new_hosts) ?? hats[0]
  return <WorkBody key={railHat} listHat={railHat} hats={hats} hat={writeHat} params={params} chooseHat={scope!.chooseHat} />
}

function WorkBody({ listHat, hats, hat, params, chooseHat }: { listHat: string; hats: HatItem[]; hat: HatItem; params: URLSearchParams; chooseHat: (hat: string) => void }) {
  const client = useClient()
  const desktop = useMediaQuery('(min-width: 768px)')
  const ids = listHat ? [listHat] : hats.map((h) => h.id)
  const list = useResource(() => listTicketsAcross(client, ids), [ids.join(',')], true)
  const rules = useResource(() => client.request<{ rules: WorkRule[] }>('GET', workApi(hat.id) + '/work-rules'), [hat.id])
  const { reload } = list
  const reloadRules = rules.reload
  useEffect(() => {
    const refresh = () => {
      if (!document.hidden) {
        reload()
        reloadRules()
      }
    }
    const timer = window.setInterval(refresh, 15000)
    window.addEventListener('focus', refresh)
    return () => {
      clearInterval(timer)
      window.removeEventListener('focus', refresh)
    }
  }, [reload, reloadRules])
  const view = params.get('view')
  const id = params.get('ticket')
  const project = params.get('project') || 'default'
  const parent = params.get('parent')
  const tickets = list.data ?? []
  function open(t: Ticket) {
    reload()
    navigate(workLink(t.hat_id, { ticket: t.id }))
  }
  const closeDialog = () => navigate(id ? workLink(hat.id, { ticket: id }) : '/work')
  if (list.accessDenied)
    return (
      <section className="wk-page"><p className="list-note form-error" role="alert">{list.error || 'Checking access…'} <Button small onClick={reload}>Retry</Button></p></section>
    )
  if (view === 'rules')
    return (
      <ProjectRules key={hat.id + '/' + project} hat={hat.id} project={project} rules={rules} projects={unique(tickets.map((t) => t.project))} openRule={params.get('rule')} />
    )
  const dialog =
    view === 'new' ? (
      <TicketDialog key={hat.id + (parent ?? '')} hat={hat.id} parent={parent} project={project} tickets={tickets} saved={open} cancel={closeDialog} />
    ) : view === 'take' ? (
      <SourceDialog rules={rules.data?.rules ?? []} hat={hat.id} project={project} tickets={tickets} target={params.get('target') ?? ''} open={open} cancel={closeDialog} />
    ) : null
  const listPane = (
    <WorkList
      hat={listHat}
      hats={hats}
      writeHat={hat}
      tickets={list.data}
      error={list.error}
      reload={reload}
      rules={rules.data?.rules ?? []}
      rulesError={rules.error}
      selected={id}
      phone={!desktop}
      chooseHat={chooseHat}
    />
  )
  const detail = id ? <TicketDetail key={id} hat={hat.id} id={id} list={tickets} onChange={reload} /> : null
  return (
    <>
      <section className="wk-page" aria-label="Work">
        <h1 className="sr-only">Work</h1>
        {desktop ? (
          <div className="wk-split">
            {listPane}
            <article className="wk-detail" aria-label="Ticket">
              {detail ?? <p className="wk-pick list-note">Pick a ticket to see it here.</p>}
            </article>
          </div>
        ) : detail ? (
          <article className="wk-detail wk-detail-page" aria-label="Ticket">
            <header className="phone-head wk-phone-head">
              <Link className="btn btn-ghost btn-icon back-btn" to="/work" aria-label="Back to Work"><Icon name="arrow-left" size={20} /></Link>
              <h1 tabIndex={-1}>Ticket</h1>
            </header>
            {detail}
          </article>
        ) : (
          listPane
        )}
      </section>
      {dialog}
    </>
  )
}
export function unique(values: string[]) {
  return [...new Set(values)].sort((a, b) => a.localeCompare(b))
}
