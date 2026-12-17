import Markdown from '../../components/Markdown'

/** Work messages use the same safe Markdown contract as session messages. */
export default function WorkMarkdown({ children }: { children: string }) {
  return <div className="work-markdown"><Markdown>{children}</Markdown></div>
}
