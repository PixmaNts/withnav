import type { ReactNode } from "react"

/**
 * A small Markdown subset rendered as React elements only: paragraphs, headings, lists, quotes, fenced code, inline
 * code, bold, italic and links. Model text is untrusted, so nothing is ever parsed as HTML: a "<script>" stays the
 * literal text "<script>", and React escapes it. Links keep only http, https and mailto targets; any other scheme
 * (javascript:, data:, file:, a relative path) is shown as plain text. Built for streaming: an unclosed fence or an
 * unclosed "**" renders as code or as literal text until the rest arrives.
 */
export function Markdown({ text, className }: { text: string; className?: string }) {
  return <div className={className}>{blocks(text)}</div>
}

const SAFE_SCHEMES = new Set(["http:", "https:", "mailto:"])

/** The URL when its scheme is allowed, else null. Relative and protocol-less targets are refused. */
export function safeHref(raw: string): string | null {
  const t = raw.trim()
  if (!/^(https?:\/\/|mailto:)/i.test(t)) return null
  try {
    const u = new URL(t)
    return SAFE_SCHEMES.has(u.protocol) ? u.href : null
  } catch { return null }
}

type Block =
  | { kind: "p"; lines: string[] }
  | { kind: "h"; level: number; text: string }
  | { kind: "ul" | "ol"; items: string[]; start: number }
  | { kind: "quote"; lines: string[] }
  | { kind: "code"; lang: string; text: string }

function parse(src: string): Block[] {
  const lines = src.replace(/\r\n?/g, "\n").split("\n")
  const out: Block[] = []
  let i = 0
  while (i < lines.length) {
    const line = lines[i]
    const fence = /^\s{0,3}(`{3,}|~{3,})\s*([\w+-]*)\s*$/.exec(line)
    if (fence) {
      const body: string[] = []
      i++
      while (i < lines.length && !new RegExp(`^\\s{0,3}${fence[1][0]}{${fence[1].length},}\\s*$`).test(lines[i])) body.push(lines[i++])
      i++ // the closing fence, or past the end while it is still streaming
      out.push({ kind: "code", lang: fence[2], text: body.join("\n") })
      continue
    }
    if (!line.trim()) { i++; continue }
    const h = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line)
    if (h) { out.push({ kind: "h", level: h[1].length, text: h[2] }); i++; continue }
    if (/^\s{0,3}>/.test(line)) {
      const q: string[] = []
      while (i < lines.length && /^\s{0,3}>/.test(lines[i])) q.push(lines[i++].replace(/^\s{0,3}>\s?/, ""))
      out.push({ kind: "quote", lines: q })
      continue
    }
    const bullet = /^\s{0,3}[-*+]\s+(.*)$/
    const num = /^\s{0,3}(\d{1,9})[.)]\s+(.*)$/
    if (bullet.test(line) || num.test(line)) {
      const ordered = !bullet.test(line)
      const re = ordered ? num : bullet
      const items: string[] = []
      const start = ordered ? Number(num.exec(line)![1]) : 1
      while (i < lines.length) {
        const m = re.exec(lines[i])
        if (m) { items.push(ordered ? m[2] : m[1]); i++; continue }
        // An indented line continues the item above it.
        if (items.length && /^\s{2,}\S/.test(lines[i]) && !bullet.test(lines[i]) && !num.test(lines[i])) { items[items.length - 1] += `\n${lines[i].trim()}`; i++; continue }
        break
      }
      out.push({ kind: ordered ? "ol" : "ul", items, start })
      continue
    }
    const p: string[] = []
    while (i < lines.length && lines[i].trim() && !/^\s{0,3}(#{1,6}\s|>|[-*+]\s|\d{1,9}[.)]\s|`{3,}|~{3,})/.test(lines[i])) p.push(lines[i++])
    if (!p.length) p.push(lines[i++]) // a line that only looked like a block start
    out.push({ kind: "p", lines: p })
  }
  return out
}

function blocks(src: string): ReactNode[] {
  return parse(src).map((b, k) => {
    switch (b.kind) {
      case "code": return (
        <pre key={k} className="my-2 overflow-x-auto rounded-lg bg-code px-3 py-2 font-mono text-meta leading-relaxed text-code-foreground">
          <code data-lang={b.lang || undefined}>{b.text}</code>
        </pre>
      )
      case "h": {
        const cls = "mt-3 mb-1 font-heading font-semibold tracking-tight first:mt-0"
        return b.level <= 2 ? <h3 key={k} className={`${cls} text-lead`}>{inline(b.text)}</h3> : <h4 key={k} className={cls}>{inline(b.text)}</h4>
      }
      case "quote": return <blockquote key={k} className="my-2 border-l-2 border-border pl-3 text-muted-foreground">{lines(b.lines)}</blockquote>
      case "ul": return <ul key={k} className="my-2 flex list-disc flex-col gap-1 pl-5">{b.items.map((t, j) => <li key={j}>{lines(t.split("\n"))}</li>)}</ul>
      case "ol": return <ol key={k} start={b.start} className="my-2 flex list-decimal flex-col gap-1 pl-5">{b.items.map((t, j) => <li key={j}>{lines(t.split("\n"))}</li>)}</ol>
      default: return <p key={k} className="my-2 first:mt-0 last:mb-0">{lines(b.lines)}</p>
    }
  })
}

const lines = (ls: string[]) => ls.map((l, i) => <span key={i}>{i > 0 && <br />}{inline(l)}</span>)

// One pass over the inline syntax, longest constructs first. Each group is one kind of span.
const INLINE = new RegExp([
  /(`+)([^`]|[^`][\s\S]*?[^`])\1(?!`)/.source, // 1-2 code
  /\*\*(?=\S)([\s\S]*?\S)\*\*/.source, // 3 bold
  /__(?=\S)([\s\S]*?\S)__/.source, // 4 bold
  /\*(?=[^\s*])([^*]*?[^\s*])\*/.source, // 5 italic
  /(?<![\p{L}\p{N}_])_(?=[^\s_])([^_]*?[^\s_])_(?![\p{L}\p{N}_])/u.source, // 6 italic
  /\[([^\]\n]+)\]\(\s*([^()\s]+)\s*\)/.source, // 7-8 link
  /((?:https?:\/\/)[^\s<>()"']*[^\s<>()"'.,;:!?])/.source, // 9 bare URL
].join("|"), "gu")

function inline(text: string, depth = 0): ReactNode[] {
  if (depth > 4) return [text]
  const out: ReactNode[] = []
  let last = 0
  for (const m of text.matchAll(INLINE)) {
    const at = m.index ?? 0
    if (at > last) out.push(text.slice(last, at))
    const k = `${depth}-${at}`
    if (m[2] !== undefined) out.push(<code key={k} className="rounded bg-code px-1 py-px font-mono text-[0.9em]">{m[2]}</code>)
    else if (m[3] !== undefined || m[4] !== undefined) out.push(<strong key={k} className="font-semibold">{inline(m[3] ?? m[4], depth + 1)}</strong>)
    else if (m[5] !== undefined || m[6] !== undefined) out.push(<em key={k}>{inline(m[5] ?? m[6], depth + 1)}</em>)
    else if (m[7] !== undefined) out.push(<Link key={k} href={m[8]}>{inline(m[7], depth + 1)}</Link>)
    else if (m[9] !== undefined) out.push(<Link key={k} href={m[9]}>{m[9]}</Link>)
    last = at + m[0].length
  }
  if (last < text.length) out.push(text.slice(last))
  return out
}

function Link({ href, children }: { href: string; children: ReactNode }) {
  const safe = safeHref(href)
  if (!safe) return <span title="Lien non affiché : seules les adresses http, https et mailto sont ouvertes">{children}</span>
  return <a href={safe} target="_blank" rel="noopener noreferrer nofollow" className="text-accent-text underline underline-offset-4 [overflow-wrap:anywhere]">{children}</a>
}
