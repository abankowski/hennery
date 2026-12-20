import Markdown from '../../components/Markdown'

/** Work messages use the same safe Markdown contract as session messages. */
export default function WorkMarkdown({ children, inline = false }: { children: string; inline?: boolean }) {
  const Tag = inline ? 'span' : 'div'
  return <Tag className="work-markdown"><Markdown inline={inline} work>{children}</Markdown></Tag>
}
