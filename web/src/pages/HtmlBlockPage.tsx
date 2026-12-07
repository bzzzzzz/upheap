import { Link } from "@tanstack/react-router";

import type { HeapRef } from "../api/client";
import { useDocumentVersion } from "../api/queries/documents";
import { FRAME_SANDBOX, FramePublisher, publisherName } from "../components/HtmlFrame";
import { linkClass } from "../components/Markdown";

/**
 * An HTML block alone, filling the window under a bar of its own, for a mockup wider than the document's column (ux.md,
 * Documents). The bar holds a link back to the document and who published the version, since the frame is the only
 * thing on a page at Upheap's address. Still in a sandboxed frame, as on the document page: the block can't navigate
 * this tab, which it could as a tab's own page. Until the version is read, or if it can't be, the bar names no one.
 */
export function HtmlBlockPage({
  heap,
  item,
  number,
  version,
  address,
}: {
  heap: HeapRef;
  item: string;
  number: number;
  version: number;
  address: string;
}) {
  const read = useDocumentVersion(heap, item, number, version);
  return (
    <div className="flex h-dvh flex-col">
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 border-b border-line bg-surface px-3 py-1 text-sm">
        <Link
          to="/teams/$team/heaps/$heap/items/$item/$document"
          params={{ team: heap.team, heap: heap.heap, item, document: `d${number}` }}
          search={{ v: version }}
          className={`${linkClass} pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center`}
        >
          ← Back to the document
        </Link>
        <p className="text-muted">
          <FramePublisher by={read.data && publisherName(read.data)} />
        </p>
      </div>
      <iframe sandbox={FRAME_SANDBOX} src={address} title="HTML block" className="block w-full flex-1 bg-white" />
    </div>
  );
}
