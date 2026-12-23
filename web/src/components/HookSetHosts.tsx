// Which hosts get a hook set: the generic host checklist, with the hook-set
// routes and status words.
import { hookSetHosts, setHookSetHosts } from '../api/hookSets'
import { useClient } from '../app-client'
import type { HatItem, HookSetHostState, HostItem } from '../generated/protocol'
import { HostChecklist, type HostWord } from './SkillHosts'

function statusWord(state: HookSetHostState | undefined): HostWord | null {
  switch (state?.status) {
    case undefined:
      return null
    case 'assigned':
      return { word: 'Assigned', tone: 'run' }
    case 'unsupported':
      return { word: 'Too old', tone: 'warn', hint: 'This host’s Hennery cannot run hook sets. Update it there.' }
    case 'offline':
      return { word: 'Waits', tone: 'wait', hint: 'Offline. It gets the hooks when it connects.' }
    default:
      return { word: 'Unknown', tone: 'idle' }
  }
}

interface Props {
  hookSetId: string
  hosts: HostItem[] | null
  hats: HatItem[] | null
  onChanged?(): void
}

export default function HookSetHosts({ hookSetId, hosts, hats, onChanged }: Props) {
  const client = useClient()
  return (
    <HostChecklist
      subject={hookSetId}
      load={() => hookSetHosts(client, hookSetId)}
      save={(ids) => setHookSetHosts(client, hookSetId, ids)}
      legend="Hosts that get this hook set"
      statusWord={statusWord}
      hosts={hosts}
      hats={hats}
      onChanged={onChanged}
    />
  )
}
