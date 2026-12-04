import { Link } from "@tanstack/react-router";

import type { HeapRef } from "../api/client";
import type { Item } from "../api/schema";
import { linkClass } from "./Markdown";
import { sectionHeadingClass } from "./sectionHeading";

/**
 * An item's documents (ux.md, The item §19): a row each in number order, with the title of the latest version as a link
 * to the document and, quiet after it, the document's name and that version. Nothing is fetched here: `item` is a
 * single-item response, the only kind that carries them. Nothing is rendered when there are none.
 */
export function ItemDocuments({ heapRef, item }: { heapRef: HeapRef; item: Item }) {
  const documents = item.documents ?? [];
  if (documents.length === 0) return null;
  return (
    <section aria-label="Documents" className="flex flex-col gap-2 border-t border-line pt-3">
      <h3 className={sectionHeadingClass}>Documents</h3>
      <ul className="flex flex-col gap-1">
        {documents.map((document) => {
          const latest = document.versions.at(-1);
          if (!latest) return null;
          return (
            <li key={document.number} className="flex items-baseline gap-2 text-sm break-words">
              <Link
                to="/teams/$team/heaps/$heap/items/$item/$document"
                params={{ team: heapRef.team, heap: heapRef.heap, item: item.key, document: `d${document.number}` }}
                className={`${linkClass} pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center`}
              >
                {latest.title}
              </Link>
              <span className="shrink-0 text-xs text-muted">
                {item.key}.d{document.number} · v{latest.number}
                {document.comments > 0 && ` · ${document.comments} ${document.comments === 1 ? "comment" : "comments"}`}
              </span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}
