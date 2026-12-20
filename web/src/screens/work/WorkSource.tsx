import { externalUrl } from '../../api/work'
import WorkMarkdown from './WorkMarkdown'

function githubPull(url: URL) {
  return url.origin === 'https://github.com' && /^\/([\w.-]+)\/([\w.-]+)\/pull\/(\d+)\/?$/.exec(url.pathname)
}

export function SourceLink({ url }: { url: string }) {
  const href = externalUrl(url)
  if (!href) return <span>{url}</span>
  const parsed = new URL(href)
  const pull = githubPull(parsed)
  const jira = parsed.hostname.endsWith('.atlassian.net') && /^\/browse\/([A-Z][A-Z0-9_]*-\d+)\/?$/.exec(parsed.pathname)
  let label = url
  if (pull && !parsed.hash && !parsed.search) label = pull[1] + '/' + pull[2] + '#' + pull[3]
  else if (jira) label = jira[1]
  return <a className="work-source-link" href={href} target="_blank" rel="noopener noreferrer">{label}</a>
}

// Existing and new observations share this fixed format from the GitHub provider.
// Other providers and future formats retain their complete original message.
export function SourceObservation({ url, text }: { url: string; text: string }) {
  const href = externalUrl(url)
  const pull = href && githubPull(new URL(href))
  const fields = pull && /^State: (\w+)\. Merge: (\w+)\. Review: (\w+)\. Checks: (\w+)\. Head: (\w+)\. Unresolved review threads: (\d+)\.$/.exec(text)
  if (!pull || !fields) return <WorkMarkdown>{text}</WorkMarkdown>
  const [, state, merge, review, checks, head, threads] = fields
  const label = (value: string) => value[0].toUpperCase() + value.slice(1).toLowerCase().replaceAll('_', ' ')
  return <dl className="work-facts work-source-facts">
    <dt>State</dt><dd>{label(state)}</dd>
    <dt>Review</dt><dd>{label(review)}</dd>
    <dt>Unresolved review threads</dt><dd>{threads}</dd>
    <dt>Checks</dt><dd>{label(checks)}</dd>
    <dt>Merge</dt><dd>{label(merge)}</dd>
    <dt>Head</dt><dd>{/^[a-f0-9]{40}$/i.test(head) ? (
      <a className="work-source-link" href={'https://github.com/' + pull[1] + '/' + pull[2] + '/commit/' + head} target="_blank" rel="noopener noreferrer" title={head}><code>{head.slice(0, 8)}</code></a>
    ) : head}</dd>
  </dl>
}
