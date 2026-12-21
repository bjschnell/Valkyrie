import { docHash } from "../lib/routes";
import { HOME } from "../lib/fleet";
import { memo, useMemo, type HTMLAttributes, type ReactNode } from "react";
import { parseInline, parseMarkdown, type MdBlock } from "../lib/chat";
import { quoteOf } from "../lib/docs";
import { DocRefs } from "./docRefs";

/** Where a link that isn't to the web goes, as a path in the session's
 * repository, or null to leave it text (ADR-0021 item 9). */
export type RelResolver = (href: string) => string | null;

/** Where a `[[wikilink]]` goes: a doc's key, or null when no doc goes by that name. */
export type WikiResolver = (target: string) => string | null;
/** A resolver and the host its docs are on. */
type Wiki = { find: WikiResolver; host: string };

/**
 * Commenting on blocks (ADR-0021 §6): headings, paragraphs, list items and code
 * blocks can be picked, each by its quote, and show how many comments they have.
 */
export interface BlockComments {
  /** The quote of the block picked, if any. */
  picked: string | null;
  pick: (quote: string) => void;
  /** Comments per quote, closed ones left out. */
  counts: Map<string, number>;
}

/** What a commentable block gets: a tap or Enter picks it. A tap on a link or
 * checkbox inside it stays theirs. */
function commentable(c: BlockComments | undefined, text: string, base?: string): HTMLAttributes<HTMLElement> {
  if (!c) return base ? { className: base } : {};
  const quote = quoteOf(text);
  const n = c.counts.get(quote) ?? 0;
  const classes = [base, "md-c", c.picked === quote && "md-picked", n > 0 && "md-commented"].filter(Boolean);
  return {
    className: classes.join(" "),
    tabIndex: 0,
    ...(n > 0 ? { "data-comments": String(n) } : {}),
    onClick: (e) => {
      if ((e.target as HTMLElement).closest("a, input, button")) return;
      if (window.getSelection()?.toString()) return;
      // A block inside a list item is picked, not the item around it.
      e.stopPropagation();
      c.pick(quote);
    },
    onKeyDown: (e) => {
      if (e.key === "Enter" && e.target === e.currentTarget) {
        e.preventDefault();
        c.pick(quote);
      }
    },
  };
}

/**
 * Markdown as agents write it: chat replies, decision and skill bodies, docs.
 * Everything is React text, so HTML in it shows as text; only http(s) links
 * open, and a `[[wikilink]]` only to a doc `wiki` knows (in docs; text elsewhere).
 * A relative link opens only where `rel` places it, as `a.md-rel` with its path.
 * Memoised: chat redraws on every clock tick, and a long reply needn't be read again.
 */
export const Markdown = memo(function Markdown({
  text,
  className,
  wiki,
  wikiHost = HOME,
  rel,
  comments,
}: {
  text: string;
  className?: string;
  wiki?: WikiResolver;
  /** The host `wiki`'s docs are on, which its links open on (#492). */
  wikiHost?: string;
  rel?: RelResolver;
  comments?: BlockComments;
}) {
  const parsed = useMemo(() => parseMarkdown(text), [text]);
  const docs = useMemo(() => (wiki ? { find: wiki, host: wikiHost } : undefined), [wiki, wikiHost]);
  return (
    <div className={className ? `md ${className}` : "md"}>
      <Blocks blocks={parsed} wiki={docs} rel={rel} comments={comments} />
    </div>
  );
});

/** A list item or quote holds markdown of its own; past this depth it shows as text. */
const MAX_DEPTH = 12;

function Blocks({
  blocks,
  wiki,
  rel,
  comments,
  depth = 0,
}: {
  blocks: MdBlock[];
  wiki?: Wiki;
  rel?: RelResolver;
  comments?: BlockComments;
  depth?: number;
}) {
  const inline = (s: string) => inlines(s, wiki, rel);
  /** What's inside a list item or quote: its text alone, or its blocks when it holds more. */
  const inner = (s: string): { text: string } | { blocks: MdBlock[] } => {
    if (depth >= MAX_DEPTH) return { text: s };
    const parsed = parseMarkdown(s);
    return parsed.length === 1 && parsed[0].t === "p" ? { text: parsed[0].text } : { blocks: parsed };
  };
  return (
    <>
      {blocks.map((b, i) => {
        switch (b.t) {
          case "p":
            return (
              <p key={i} {...commentable(comments, b.text)}>
                {inline(b.text)}
              </p>
            );
          case "h":
            return (
              <div key={i} {...commentable(comments, b.text, `md-h md-h${Math.min(b.level, 3)}`)}>
                {inline(b.text)}
              </div>
            );
          case "code":
            return (
              <pre key={i} {...commentable(comments, b.text, "md-code")} data-lang={b.lang || undefined}>
                {b.text}
              </pre>
            );
          case "table":
            return (
              <div key={i} className="md-table-wrap">
                <table className="md-grid">
                  <thead>
                    <tr>
                      {b.head.map((c, k) => (
                        <th key={k} style={b.align[k] ? { textAlign: b.align[k] } : undefined}>
                          {inline(c)}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {b.rows.map((r, j) => (
                      <tr key={j}>
                        {r.map((c, k) => (
                          <td key={k} style={b.align[k] ? { textAlign: b.align[k] } : undefined}>
                            {inline(c)}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            );
          case "pre":
            return (
              <pre key={i} className="md-code md-table">
                {b.text}
              </pre>
            );
          case "list": {
            const List = b.ordered ? "ol" : "ul";
            return (
              <List key={i} start={b.start} className={b.checks ? "md-tasks" : undefined}>
                {b.items.map((item, j) => {
                  const check = b.checks?.[j];
                  const box = check != null && (
                    <input type="checkbox" checked={check} disabled readOnly aria-label={check ? "done" : "not done"} />
                  );
                  const base = check == null ? undefined : check ? "md-task done" : "md-task";
                  const body = inner(item);
                  if ("text" in body) {
                    return (
                      <li key={j} {...commentable(comments, body.text, base)}>
                        {box}
                        {inline(body.text)}
                      </li>
                    );
                  }
                  // An item holding more than a line: its parts are picked one by one.
                  return (
                    <li key={j} className={base ? `${base} md-li-blocks` : "md-li-blocks"}>
                      {box}
                      <Blocks blocks={body.blocks} wiki={wiki} rel={rel} comments={comments} depth={depth + 1} />
                    </li>
                  );
                })}
              </List>
            );
          }
          case "quote": {
            const body = inner(b.text);
            return (
              <blockquote key={i}>
                {"text" in body ? (
                  inline(body.text)
                ) : (
                  <Blocks blocks={body.blocks} wiki={wiki} rel={rel} comments={comments} depth={depth + 1} />
                )}
              </blockquote>
            );
          }
          case "hr":
            return <hr key={i} />;
        }
      })}
    </>
  );
}

function inlines(text: string, wiki?: Wiki, rel?: RelResolver): ReactNode[] {
  return parseInline(text).map((part, i) => {
    switch (part.t) {
      case "wiki": {
        const key = wiki?.find(part.target) ?? null;
        if (key === null) return wiki ? <span key={i} className="md-wiki missing" title="No doc goes by that name">{part.v}</span> : `[[${part.v}]]`;
        return (
          <a key={i} className="md-wiki" href={docHash(key, wiki?.host)}>
            {part.v}
          </a>
        );
      }
      case "text":
        return <DocRefs key={i} text={part.v} />;
      case "code":
        return (
          <code key={i}>
            <DocRefs text={part.v} />
          </code>
        );
      // Emphasis can hold code and links: `**`lib.rs`**`, `*see [docs](https://…)*`.
      case "b":
        return <strong key={i}>{inlines(part.v, wiki, rel)}</strong>;
      case "i":
        return <em key={i}>{inlines(part.v, wiki, rel)}</em>;
      case "s":
        return <del key={i}>{inlines(part.v, wiki, rel)}</del>;
      case "rel": {
        const path = rel?.(part.href) ?? null;
        if (path === null) return part.v;
        return (
          <a key={i} className="md-rel" href="#" data-path={path} title={path}>
            {part.v}
          </a>
        );
      }
      case "a":
        return (
          <a key={i} href={part.href} target="_blank" rel="noreferrer noopener">
            {part.v}
          </a>
        );
    }
  });
}
