// Dates in words for the Settings rows: "5 hours ago", "on 15 Jan".
const WHEN = new Intl.DateTimeFormat([], { day: 'numeric', month: 'short' })

export function agoWords(iso: string | undefined, now = Date.now()): string {
  if (!iso) return ''
  const s = Math.floor((now - new Date(iso).getTime()) / 1000)
  if (isNaN(s)) return iso
  if (s < 120) return 'just now'
  const m = Math.floor(s / 60); if (m < 60) return `${m} minutes ago`
  const h = Math.floor(m / 60); if (h < 2) return 'an hour ago'
  if (h < 24) return `${h} hours ago`
  const d = Math.floor(h / 24); if (d === 1) return 'yesterday'
  if (d < 30) return `${d} days ago`
  return `on ${WHEN.format(new Date(iso))}`
}

/** "15 Jan", or the text as sent when the browser cannot read it. */
export function dayWords(iso: string | undefined): string {
  if (!iso) return ''
  const d = new Date(iso)
  return isNaN(d.getTime()) ? iso : WHEN.format(d)
}

/** "Chrome on macOS" from a User-Agent, or its text when it names no known browser. */
export function browserName(ua: string): string {
  const os = /iPhone|iPad|iPod/.test(ua) ? 'iOS' : /Android/.test(ua) ? 'Android' : /Mac OS X|Macintosh/.test(ua) ? 'macOS' : /Windows/.test(ua) ? 'Windows' : /CrOS/.test(ua) ? 'ChromeOS' : /Linux/.test(ua) ? 'Linux' : ''
  const browser = /Edg\//.test(ua) ? 'Edge' : /OPR\/|Opera/.test(ua) ? 'Opera' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\/|CriOS\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : ''
  if (!browser) return ua
  return os ? `${browser} on ${os}` : browser
}
