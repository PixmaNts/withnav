import { createContext, memo, useContext, useState, type ReactElement, type ReactNode } from "react";
import ReactMarkdown, { defaultUrlTransform, type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { useChatWords } from "../session/labels";

/** Opens a file in the editor beside the chat. Absent (nav web, Bosco): paths stay plain text. */
export const OpenFileContext = createContext<((path: string, line?: number) => void) | null>(null);

/** `path`, `path:line`, `path:line:column` or `path#Lline`; an address or an anchor is no file. */
function fileRef(value: string): { path: string; line?: number } | null {
  const at = /(?::([1-9]\d*)(?::[1-9]\d*)?|#L([1-9]\d*))$/.exec(value);
  const path = at ? value.slice(0, at.index) : value;
  // Two letters before the colon: a drive letter is not a scheme.
  if (!path || /^([a-z][\w+.-]+:|\/\/|#)/i.test(path)) return null;
  return { path, ...(at ? { line: Number(at[1] ?? at[2]) } : {}) };
}

/** The button that opens `path` at `line`, where the chat has an editor. */
export function FileLink({ path, line, children }: { path: string; line?: number; children?: React.ReactNode }) {
  const open = useContext(OpenFileContext);
  if (!open) return <>{children}</>;
  return (
    <button type="button" className="link-btn file-link" title={`Open ${path}${line ? `:${line}` : ""}`} onClick={() => open(path, line)}>
      <Plain>{children}</Plain>
    </button>
  );
}

/** Inside a link or a button, a path is not a second one. */
function Plain({ children }: { children?: ReactNode }) {
  return <OpenFileContext.Provider value={null}>{children}</OpenFileContext.Provider>;
}

/** The address as written: react-markdown percent-encodes it, not always into something decodable. */
function written(href: string): string {
  try {
    return decodeURI(href);
  } catch {
    return href;
  }
}

/** A path in running text or in inline code: it has a folder, so that `e.g.` or `v0.7.1` is none. */
const PATH = String.raw`(?:\.{1,2}\/|\/)?[\w@.-]+(?:\/[\w@.-]+)+\.[A-Za-z0-9]+(?::[1-9]\d*(?::[1-9]\d*)?|#L[1-9]\d*)?`;
const IN_TEXT = new RegExp(String.raw`(?<![\w/:])${PATH}`, "g");
const WHOLE = new RegExp(`^${PATH}$`);

type Node = { type: string; value?: string; url?: string; children?: Node[] };

/** A remark plugin: the paths written in the text become links. */
function linkPaths() {
  const split = (value: string): Node[] => {
    const out: Node[] = [];
    let at = 0;
    for (const match of value.matchAll(IN_TEXT)) {
      out.push({ type: "text", value: value.slice(at, match.index) }, { type: "link", url: match[0], children: [{ type: "text", value: match[0] }] });
      at = match.index + match[0].length;
    }
    out.push({ type: "text", value: value.slice(at) });
    return out;
  };
  const walk = (node: Node) => {
    if (!node.children || node.type === "link" || node.type === "linkReference") return;
    node.children = node.children.flatMap((child) => {
      if (child.type === "text") return split(child.value ?? "");
      walk(child);
      return [child];
    });
  };
  return walk;
}

/** The lines of a diff, the added and the removed ones coloured. */
export function DiffLines({ diff }: { diff: string }) {
  // `+++ b/x` and `--- a/x` name the files before the first hunk; inside one they are changed lines.
  let hunk = false;
  return diff.split("\n").map((line, i) => {
    if (line.startsWith("@@")) hunk = true;
    else if (line.startsWith("diff ")) hunk = false;
    const header = !hunk && /^(\+\+\+|---)( |$)/.test(line);
    const kind = header ? "ctx" : line.startsWith("+") ? "add" : line.startsWith("-") ? "del" : "ctx";
    return <div key={i} className={kind}>{line || " "}</div>;
  });
}

/** A fenced block: copied by its button; a diff is coloured, a diagram's source is named. */
function CodeBlock({ children }: { children?: ReactNode }) {
  const words = useChatWords().code;
  const [copied, setCopied] = useState(false);
  if (!words) return <pre>{children}</pre>;
  const code = (children as ReactElement<{ className?: string; children?: ReactNode }>).props;
  const source = String(code.children ?? "").replace(/\n$/, "");
  const language = /language-(\S+)/.exec(code.className ?? "")?.[1];
  return (
    <div className="code-block">
      <div className="code-head">
        {language === "mermaid" && <span className="muted">{words.mermaid}</span>}
        {/* No clipboard on a page served over plain HTTP to another machine. */}
        {navigator.clipboard && (
          <button type="button" className="link-btn" onMouseLeave={() => setCopied(false)} onClick={() => void navigator.clipboard.writeText(source).then(() => setCopied(true))}>
            {copied ? words.copied : words.copy}
          </button>
        )}
      </div>
      <pre>{language === "diff" ? <DiffLines diff={source} /> : children}</pre>
    </div>
  );
}

// Raw HTML in model output is never rendered: react-markdown escapes it unless
// a rehype-raw plugin is added, and none is. Links to addresses open outside the app.
const components: Components = {
  pre: CodeBlock,
  a: function Link({ href, children }) {
    const file = useContext(OpenFileContext) && href ? fileRef(written(href)) : null;
    if (file) return <FileLink {...file}>{children}</FileLink>;
    return (
      <a href={href} target="_blank" rel="noopener noreferrer">
        <Plain>{children}</Plain>
      </a>
    );
  },
  code: function Code({ node: _, children, ...props }) {
    // A fenced block ends with a newline, which no path matches: only inline code is a link.
    const file = typeof children === "string" && WHOLE.test(children) ? fileRef(children) : null;
    return <code {...props}>{file ? <FileLink {...file}>{children}</FileLink> : children}</code>;
  },
};

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  const linked = !!useContext(OpenFileContext);
  return (
    <div className="md">
      <ReactMarkdown
        remarkPlugins={linked ? [remarkGfm, linkPaths] : [remarkGfm]}
        // `main.py:6` reads as a scheme and would be emptied.
        urlTransform={(url) => (linked && fileRef(url) ? url : defaultUrlTransform(url))}
        components={components}
        skipHtml
      >
        {text}
      </ReactMarkdown>
    </div>
  );
});
