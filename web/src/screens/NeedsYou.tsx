// Needs you (redesign 2026-12 §3). The rail names the page; a phone has
// its own header and the hat switch under it.
import HatSwitch from '../components/HatSwitch'
import NeedsYouQueue from '../components/NeedsYouQueue'
import { useSessionScope } from '../components/SessionScope'
export default function NeedsYou() {
  const scope = useSessionScope()
  return <div className="overview needs-you">
    <header className="overview-head phone-head"><h1>Needs you</h1></header>
    {scope && <div className="list-hats"><HatSwitch hats={scope.hats} hat={scope.hat} onHat={scope.chooseHat} waiting={scope.list.counts.hats} /></div>}
    <NeedsYouQueue />
  </div>
}
