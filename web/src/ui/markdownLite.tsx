import type { ReactNode } from "react";

// A small, safe subset of Markdown for release notes (ADR-0037): headings, bullet lists,
// paragraphs, **bold**, `code`, [links](https://...) and bare http(s) URLs. The text is parsed
// into a tree and rendered as React elements, so nothing is ever interpreted as HTML: tags in the
// source show up as text, and a link target must be http or https.

export type Inline =
  | { t: "text"; s: string }
  | { t: "bold"; s: string }
  | { t: "code"; s: string }
  | { t: "link"; s: string; href: string };

export type Block =
  | { t: "heading"; level: 1 | 2 | 3; inline: Inline[] }
  | { t: "list"; items: Inline[][] }
  | { t: "paragraph"; inline: Inline[] };

/** The URL when it is a plain http(s) address, else null. */
export function safeHref(raw: string): string | null {
  try {
    const url = new URL(raw);
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
  } catch {
    return null;
  }
}

const INLINE = /\*\*([^*]+)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)|(https?:\/\/[^\s<>)]+)/g;

export function parseInline(text: string): Inline[] {
  const out: Inline[] = [];
  let last = 0;
  for (const m of text.matchAll(INLINE)) {
    const at = m.index ?? 0;
    if (at > last) out.push({ t: "text", s: text.slice(last, at) });
    last = at + m[0].length;
    if (m[1] !== undefined) out.push({ t: "bold", s: m[1] });
    else if (m[2] !== undefined) out.push({ t: "code", s: m[2] });
    else if (m[3] !== undefined && m[4] !== undefined) {
      const href = safeHref(m[4]);
      // A link with a foreign scheme (javascript:, data:, ...) is shown as its label only.
      out.push(href ? { t: "link", s: m[3], href } : { t: "text", s: m[3] });
    } else if (m[5] !== undefined) {
      const href = safeHref(m[5]);
      out.push(href ? { t: "link", s: m[5], href } : { t: "text", s: m[5] });
    }
  }
  if (last < text.length) out.push({ t: "text", s: text.slice(last) });
  return out;
}

export function parseMarkdownLite(source: string): Block[] {
  const blocks: Block[] = [];
  let paragraph: string[] = [];
  let list: Inline[][] | null = null;
  const flush = () => {
    if (paragraph.length > 0) {
      blocks.push({ t: "paragraph", inline: parseInline(paragraph.join(" ")) });
      paragraph = [];
    }
    if (list) {
      blocks.push({ t: "list", items: list });
      list = null;
    }
  };
  for (const raw of source.replace(/\r\n?/g, "\n").split("\n")) {
    const line = raw.trim();
    const heading = /^(#{1,6})\s+(.*)$/.exec(line);
    const bullet = /^(?:[-*+]|\d+\.)\s+(.*)$/.exec(line);
    if (line === "") {
      flush();
    } else if (heading) {
      flush();
      const level = Math.min(3, (heading[1] ?? "#").length) as 1 | 2 | 3;
      blocks.push({ t: "heading", level, inline: parseInline(heading[2] ?? "") });
    } else if (bullet) {
      if (paragraph.length > 0) flush();
      list ??= [];
      list.push(parseInline(bullet[1] ?? ""));
    } else {
      if (list) flush();
      paragraph.push(line);
    }
  }
  flush();
  return blocks;
}

function renderInline(parts: Inline[]): ReactNode[] {
  return parts.map((p, i) => {
    switch (p.t) {
      case "bold":
        return <strong key={i}>{p.s}</strong>;
      case "code":
        return (
          <code key={i} className="rounded bg-surface-2 px-1 py-0.5 font-mono text-[0.85em]">
            {p.s}
          </code>
        );
      case "link":
        return (
          <a
            key={i}
            href={p.href}
            target="_blank"
            rel="noopener noreferrer"
            className="text-accent underline-offset-2 hover:underline"
          >
            {p.s}
          </a>
        );
      default:
        return p.s;
    }
  });
}

/** Release notes (or any untrusted Markdown-lite text) as React elements. */
export function MarkdownLite({ text, className }: { text: string; className?: string }) {
  const blocks = parseMarkdownLite(text);
  return (
    <div className={className} data-testid="markdown-lite">
      {blocks.map((b, i) => {
        if (b.t === "heading") {
          return (
            <p key={i} className="mt-3 mb-1 text-sm font-semibold first:mt-0">
              {renderInline(b.inline)}
            </p>
          );
        }
        if (b.t === "list") {
          return (
            <ul key={i} className="my-1 list-disc space-y-0.5 pl-5">
              {b.items.map((item, j) => (
                <li key={j}>{renderInline(item)}</li>
              ))}
            </ul>
          );
        }
        return (
          <p key={i} className="my-1">
            {renderInline(b.inline)}
          </p>
        );
      })}
    </div>
  );
}
