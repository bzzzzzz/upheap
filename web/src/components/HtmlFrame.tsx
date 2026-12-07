import { useEffect, useMemo, useRef, useState } from "react";

import { apiUrl } from "../api/address";
import { BASE } from "../basePath";
import { htmlTitle } from "./fence";
import { linkClass } from "./Markdown";

const START_HEIGHT = 160;
const MIN_HEIGHT = 48;
const MAX_HEIGHT = 1600;

type HeapRef = { team: string; heap: string };

/** The address the API serves a version's HTML block from, to frames only. */
export function htmlBlockAddress(heap: HeapRef, item: string, document: number, version: number, key: string): string {
  return apiUrl(
    `/api/v1/teams/${heap.team}/heaps/${heap.heap}/items/${item}/documents/${document}/versions/${version}/blocks/${key}`,
  );
}

/** The web app's page that shows a version's HTML block alone, full width. */
export function htmlBlockPage(heap: HeapRef, item: string, document: number, version: number, key: string): string {
  return `${BASE}/teams/${heap.team}/heaps/${heap.heap}/items/${item}/d${document}/versions/${version}/blocks/${key}`;
}

/** Who published a version, as the document's header and the line above its HTML blocks name them. */
export function publisherName({
  created_by,
  run_id,
}: {
  created_by?: { display_name: string } | null;
  run_id?: string | null;
}): string {
  const name = created_by?.display_name ?? "Someone";
  return run_id ? `${name}'s agent` : name;
}

/** The line above every HTML block, outside its frame: who made it, and that Upheap never asks for a password in it. */
export function FramePublisher({ by }: { by?: string }) {
  return <span>{by !== undefined && `HTML by ${by}, not Upheap. `}Upheap never asks for your password here.</span>;
}

/** What never goes in a frame's `sandbox`, and why, is in `HtmlFrame`'s comment. */
export const FRAME_SANDBOX = "allow-scripts";

/**
 * An `html` fenced block, shown live from its own address in a sandboxed frame, under a line naming who published it.
 * The block's own scripts don't run (the server's CSP allows only the height script); `allow-scripts` is there for that
 * one, and alone gives the page an opaque origin: it can't read the app's cookies or storage, call the API as the
 * reader, or reach the frame around it. Never add `allow-same-origin` (it would give the page the app's origin),
 * `allow-forms`, `allow-popups`, `allow-top-navigation` or `allow-modals`. The page reports its height with
 * `postMessage`; past the cap the frame scrolls inside. "Open full width" opens the web app's page for the block, which
 * frames it the same way: its own
 * address is served to frames only, as a tab's page it could navigate the tab anywhere.
 */
export function HtmlFrame({ text, address, page, by }: { text: string; address: string; page: string; by: string }) {
  // Parsing up to 256 KB on every height message would be wasted: the text doesn't change.
  const title = useMemo(() => htmlTitle(text) ?? "HTML block", [text]);
  const frame = useRef<HTMLIFrameElement>(null);
  const [size, setSize] = useState({ height: START_HEIGHT, capped: false });
  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      const reported: unknown = event.data?.upheapFrameHeight;
      if (event.source !== frame.current?.contentWindow || typeof reported !== "number" || !Number.isFinite(reported)) {
        return;
      }
      const cap = Math.min(Math.round(0.8 * window.innerHeight), MAX_HEIGHT);
      setSize({ height: Math.min(Math.max(reported, MIN_HEIGHT), cap), capped: reported > cap });
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);
  return (
    <div className="flex flex-col gap-1">
      <p className="text-sm text-muted">
        <FramePublisher by={by} />
      </p>
      <iframe
        ref={frame}
        sandbox={FRAME_SANDBOX}
        src={address}
        title={title}
        style={{ height: size.height }}
        className="block w-full rounded-lg border border-line bg-white"
      />
      <p className="flex items-center justify-end gap-2 text-sm">
        {size.capped && <span className="text-ink-soft">Scrolls inside</span>}
        <a
          href={page}
          target="_blank"
          rel="noopener noreferrer"
          className={`${linkClass} max-sm:inline-flex max-sm:min-h-11 max-sm:items-center`}
        >
          Open full width ↗
        </a>
      </p>
    </div>
  );
}
