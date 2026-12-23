// The list's grouping, inside the Filters popover (redesign 2026-12 §4):
// sections per hat or per host, then a box per project or none.
import { useSessionScope } from './SessionScope'
export default function SessionGroupingControls() {
  const scope = useSessionScope()
  if (!scope) return null
  return <>
    <div className="field"><label className="field-label" htmlFor="f-group">Sections</label><select id="f-group" className="ui-select" aria-label="Group" value={scope.group} onChange={e => scope.setGroup(e.target.value as typeof scope.group)}><option value="hat">Hat</option><option value="host">Host</option></select></div>
    <div className="field"><label className="field-label" htmlFor="f-subgroup">Group by</label><select id="f-subgroup" className="ui-select" aria-label="Group by" value={scope.subgroup} onChange={e => scope.setSubgroup(e.target.value as typeof scope.subgroup)}><option value="project">Project</option><option value="none">Nothing</option></select></div>
  </>
}
