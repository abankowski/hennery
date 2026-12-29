// The adapter's own words to the operator (ACP v2 `notice`), such as the
// usage limit that stopped a turn: in the open, since nothing else may say
// why. The text comes from outside and is plain: no Markdown, no HTML, only
// its web addresses are links, each showing where it goes.
import { externalUrl } from '../../api/work'
import { visible } from '../../lib/text'
import { clockTime } from '../../lib/time'
import { Icon } from '../ui/Icon'
import type { ItemOf } from './types'

const TONE = {
  error: { word: 'Error', callout: 'ui-callout-fail', icon: 'exclamation-triangle' },
  warning: { word: 'Warning', callout: 'ui-callout-warn', icon: 'exclamation-triangle' },
  info: { word: 'Notice', callout: 'ui-callout-info', icon: 'information-circle' },
} as const

/** A web address up to a space, a quote, a bracket or a character that
 *  does not show; the punctuation that ends a sentence is not part of it. */
const ADDRESS = /(https?:\/\/[^\s<>"'`()[\]{}\p{Cf}\p{Cc}\p{Default_Ignorable_Code_Point}]*[^\s<>"'`()[\]{}\p{Cf}\p{Cc}\p{Default_Ignorable_Code_Point}.,;:!?])/u

function line(text: string) {
  // Split by one capturing group: the odd parts are the addresses.
  return text.split(ADDRESS).map((part, i) => {
    const href = i % 2 === 1 ? externalUrl(part) : null
    return href ? <a key={i} href={href} target="_blank" rel="noopener noreferrer">{part}</a> : visible(part)
  })
}

export default function Notice({ item }: { item: ItemOf<'marker'> }) {
  const tone = item.reason === 'error' || item.reason === 'warning' ? TONE[item.reason] : TONE.info
  const clock = clockTime(item.ts)
  return (
    <div className={`notice ui-callout ${tone.callout} fade-in`}>
      <Icon name={tone.icon} size={16} />
      <div>
        <p className="notice-head">{tone.word}{clock && ` · ${clock}`}</p>
        <p className="notice-text">
          {(item.text ?? '').split('\n').map((text, i) => <bdi key={i}>{i > 0 && '\n'}{line(text)}</bdi>)}
        </p>
      </div>
    </div>
  )
}
