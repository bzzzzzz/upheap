import { memo, useMemo } from "react";
import ReactMarkdown, { defaultUrlTransform, type Components } from "react-markdown";
import remarkBreaks from "remark-breaks";
import remarkGfm from "remark-gfm";

/** How a link in text written by people and agents looks. */
export const linkClass = "text-accent-ink underline";

/**
 * Text written by other people is shown here, never run: raw HTML is skipped (`skipHtml`, and no `rehype-raw`),
 * react-markdown's default URL transform stays on so a `javascript:` link is dropped, and an image is never loaded from
 * a remote address, which would tell its host who read the item. It reads as a link to the image instead. The one
 * image that loads is a document's own, `image:<sha256>`, from the item's images endpoint, and only where the caller
 * gives `images` (the document page).
 */
/** An image as a link to it, never loaded. An `image:` address, which only a document's page loads, reads as its alt. */
function LinkedImage({ src, alt }: { src?: string | Blob; alt?: string }) {
  return typeof src === "string" && src !== "" && !src.startsWith("image:") ? (
    <a href={src} target="_blank" rel="noopener noreferrer" className={linkClass}>
      {alt || src}
    </a>
  ) : (
    <>{alt}</>
  );
}

const baseComponents: Components = {
  a: ({ href, children }) => {
    // A link the URL transform dropped (an unsafe one) reads as the text it was written over.
    if (href === undefined || href === "") return <span>{children}</span>;
    // An in-page anchor, such as a footnote's, moves in place; every other link opens a tab, so the app stays open.
    const inPage = href.startsWith("#");
    return (
      <a href={href} {...(inPage ? {} : { target: "_blank", rel: "noopener noreferrer" })} className={linkClass}>
        {children}
      </a>
    );
  },
  img: ({ src, alt }) => <LinkedImage src={src} alt={alt} />,
  ul: ({ className, children }) => (
    <ul className={className?.includes("contains-task-list") ? "flex flex-col gap-0.5" : "list-disc pl-5"}>
      {children}
    </ul>
  ),
  ol: ({ children }) => <ol className="list-decimal pl-5">{children}</ol>,
  input: ({ checked }) => <input type="checkbox" checked={checked ?? false} disabled readOnly className="mr-1.5" />,
  blockquote: ({ children }) => (
    <blockquote className="flex flex-col gap-2 border-l-2 border-line-strong pl-3 text-ink-soft">{children}</blockquote>
  ),
  hr: () => <hr className="border-line" />,
  pre: ({ children }) => (
    <pre className="overflow-x-auto rounded-lg bg-sunken p-2 font-mono text-[13px] [&>code]:bg-transparent [&>code]:p-0">
      {children}
    </pre>
  ),
  code: ({ children }) => <code className="rounded bg-sunken px-1 font-mono text-[13px]">{children}</code>,
  table: ({ children }) => (
    <div className="overflow-x-auto">
      <table className="border-collapse text-left">{children}</table>
    </div>
  ),
  th: ({ children }) => <th className="border border-line px-2 py-1 font-semibold">{children}</th>,
  td: ({ children }) => <td className="border border-line px-2 py-1">{children}</td>,
};

/** The headings of text in the item's pane: the item's own are h2 and h3, so the text's go below them, and all read small. */
const paneHeadings: Components = {
  h1: ({ children }) => <h4 className="mt-1 text-[15px] font-semibold first:mt-0">{children}</h4>,
  h2: ({ children }) => <h4 className="mt-1 text-sm font-semibold first:mt-0">{children}</h4>,
  h3: ({ children }) => <h4 className="mt-1 text-sm font-semibold first:mt-0">{children}</h4>,
  h4: ({ children }) => <h5 className="mt-1 text-sm font-semibold first:mt-0">{children}</h5>,
  h5: ({ children }) => <h5 className="mt-1 text-sm font-semibold first:mt-0">{children}</h5>,
  h6: ({ children }) => <h5 className="mt-1 text-sm font-semibold first:mt-0">{children}</h5>,
};

/** The headings of a document's text: the page's own title is the h1, so the text's `#` is an h2, and they read large. */
const documentHeadings: Components = {
  h1: ({ children }) => <h2 className="mt-2 text-2xl font-semibold first:mt-0">{children}</h2>,
  h2: ({ children }) => <h3 className="mt-2 text-xl font-semibold first:mt-0">{children}</h3>,
  h3: ({ children }) => <h4 className="mt-1 text-lg font-semibold first:mt-0">{children}</h4>,
  h4: ({ children }) => <h5 className="mt-1 text-base font-semibold first:mt-0">{children}</h5>,
  h5: ({ children }) => <h5 className="mt-1 text-sm font-semibold first:mt-0">{children}</h5>,
  h6: ({ children }) => <h5 className="mt-1 text-sm font-semibold first:mt-0">{children}</h5>,
};

const IMAGE_ADDRESS = /^image:([0-9a-f]{64})$/;

/** Keeps an `image:<sha256>` address on an `img`'s `src`, which the default transform drops, and leaves the rest to it. */
function urlTransform(url: string, key: string, node: { tagName?: string }): string {
  return key === "src" && node.tagName === "img" && IMAGE_ADDRESS.test(url) ? url : defaultUrlTransform(url);
}

/** The `img` of a document's page: an address of the item's own images loads, at most the column's width. */
function documentImage(images: (sha: string) => string): Components["img"] {
  return ({ src, alt }) => {
    const sha = typeof src === "string" ? IMAGE_ADDRESS.exec(src)?.[1] : undefined;
    if (sha !== undefined) {
      return <img src={images(sha)} alt={alt ?? ""} loading="lazy" className="h-auto max-w-full" />;
    }
    return <LinkedImage src={src} alt={alt} />;
  };
}

const components: Record<"pane" | "document", Components> = {
  pane: { ...baseComponents, ...paneHeadings },
  document: { ...baseComponents, ...documentHeadings },
};

/**
 * Short text in the pane keeps a single newline as a line break, so text written as plain text reads as it was typed.
 * A document is usually written in an editor and hard-wrapped, so its single newlines join, as Markdown has it.
 */
const remarkPlugins = { pane: [remarkGfm, remarkBreaks], document: [remarkGfm] };

/**
 * Markdown text written by people and agents (ux.md, Markdown text), read-only. GitHub-flavoured. `className` sets
 * the text colour. Memoised on the text, so a render that leaves the text alone doesn't parse it again. `variant` sets
 * the headings and line breaks: `"pane"` for text in the item's pane, with small headings, and `"document"` for a
 * document's. `images` gives the URL of a document image from its hash; without it, an `image:` address reads as its
 * alt text.
 */
export const Markdown = memo(function Markdown({
  text,
  className = "text-ink",
  variant = "pane",
  images,
}: {
  text: string;
  className?: string;
  variant?: "pane" | "document";
  images?: (sha: string) => string;
}) {
  const used = useMemo(
    () => (images ? { ...components[variant], img: documentImage(images) } : components[variant]),
    [variant, images],
  );
  return (
    <div className={`flex flex-col gap-2 text-sm leading-normal break-words ${className}`}>
      <ReactMarkdown remarkPlugins={remarkPlugins[variant]} skipHtml urlTransform={urlTransform} components={used}>
        {text}
      </ReactMarkdown>
    </div>
  );
});
