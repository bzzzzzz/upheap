import { Link } from "@tanstack/react-router";
import { useCallback } from "react";

import { apiUrl } from "../api/address";
import { isNotFound, type HeapRef } from "../api/client";
import type { DocumentBlock, DocumentVersion } from "../api/schema";
import { useDocumentComments, useDocumentVersion } from "../api/queries/documents";
import { useItem } from "../api/queries/items";
import { DocumentVerdict } from "../components/DocumentVerdict";
import { BlockMargin, BlockThreads, CommentsPanel, useCommentsUi } from "../components/DocumentComments";
import { placeThreads } from "../components/documentThreads";
import { WIDE, useMedia } from "../components/media";
import { Markdown } from "../components/Markdown";
import { ChartBlock } from "../components/ChartBlock";
import { HtmlFrame, htmlBlockAddress, htmlBlockPage } from "../components/HtmlFrame";
import { MermaidDiagram } from "../components/MermaidDiagram";
import { NotFound } from "../components/NotFound";
import { RequestId } from "../components/RequestId";

/**
 * One version of a document of an item (ux.md, Documents): its title, who published it and when, a picker of the
 * versions, its blocks in order, and the comments on it. `version` is the one asked for; the latest without it. Raw HTML
 * is shown as text, and every other block as Markdown, so the same sanitising applies as everywhere.
 */
export function DocumentPage({
  heap,
  item,
  number,
  version,
  onVersion,
}: {
  heap: HeapRef;
  item: string;
  number: number;
  version: number | undefined;
  /** Shows version `n`, or the latest for `undefined`. */
  onVersion: (n: number | undefined) => void;
}) {
  const read = useDocumentVersion(heap, item, number, version);

  if (read.isPending) return <p className="py-16 text-center text-muted">Loading…</p>;
  // A failed refetch keeps the text on screen; only a first read that failed shows the error.
  if (read.data === undefined) {
    if (isNotFound(read.error)) {
      return (
        <NotFound heading="This document isn't here" line="It doesn't exist, or you can't see the heap it is in." />
      );
    }
    return (
      <>
        <p role="alert" className="py-16 text-center text-overdue-ink">
          {read.error.message}
        </p>
        <RequestId error={read.error} className="justify-center" />
      </>
    );
  }

  return <LoadedDocument heap={heap} item={item} number={number} shown={read.data} onVersion={onVersion} />;
}

/** The document once its version has been read, with its comments beside it or after it. */
function LoadedDocument({
  heap,
  item,
  number,
  shown,
  onVersion,
}: {
  heap: HeapRef;
  item: string;
  number: number;
  shown: DocumentVersion;
  onVersion: (n: number | undefined) => void;
}) {
  const comments = useDocumentComments(heap, item, number);
  // A document's images come from its own item's endpoint, and nowhere else.
  const images = useCallback(
    (sha: string) => apiUrl(`/api/v1/teams/${heap.team}/heaps/${heap.heap}/items/${item}/images/${sha}`),
    [heap.team, heap.heap, item],
  );
  // A block's addresses, of the shown version, so they never change under it.
  const frames = useCallback(
    (key: string) => ({
      address: htmlBlockAddress(heap, item, number, shown.number, key),
      page: htmlBlockPage(heap, item, number, shown.number, key),
    }),
    [heap, item, number, shown.number],
  );
  // The item is usually cached already. Until it is here, nothing offers a form.
  const itemRead = useItem(heap, item);
  const wide = useMedia(WIDE);
  const ui = useCommentsUi({
    heap,
    item,
    number,
    version: shown.number,
    canComment: itemRead.data?.allowed_actions.includes("comment") ?? false,
    wide,
  });
  const placed = comments.data && placeThreads(comments.data.comments, shown.blocks);
  const total = comments.data?.comments.length ?? 0;
  const panel = (
    <CommentsPanel
      ui={ui}
      placed={placed}
      total={total}
      failed={comments.data === undefined ? comments.error : null}
      withBlocks={wide}
    />
  );
  const verdict = (
    <DocumentVerdict
      heap={heap}
      item={item}
      number={number}
      shown={shown.number}
      comments={comments.data?.comments}
      wide={wide}
    />
  );
  const versions = shown.document.versions;
  const latest = versions.at(-1)?.number ?? shown.number;
  const author = shown.created_by?.display_name ?? "Someone";
  return (
    <div className="flex items-start gap-8 pt-4">
      <div className="flex min-w-0 max-w-3xl flex-1 flex-col gap-4">
        <article className="flex flex-col gap-4">
          <header className="flex flex-col gap-2">
            <h1 className="text-2xl font-semibold break-words">{shown.title}</h1>
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted">
              <span className="font-mono">
                {item}.d{number}
              </span>
              <select
                aria-label="Version"
                value={shown.number}
                onChange={(e) => {
                  const n = Number(e.target.value);
                  onVersion(n === latest ? undefined : n);
                }}
                className="h-8 cursor-pointer rounded-lg border border-line bg-surface px-2 font-medium text-ink pointer-coarse:h-11"
              >
                {[...versions].reverse().map((summary) => (
                  <option key={summary.number} value={summary.number}>
                    v{summary.number} of {latest}
                  </option>
                ))}
              </select>
              <span>
                <span className="font-semibold text-ink">{shown.run_id ? `${author}'s agent` : author}</span> ·{" "}
                {shown.created_label}
              </span>
              <Link
                to="/teams/$team/heaps/$heap/items/$item"
                params={{ team: heap.team, heap: heap.heap, item }}
                className="ml-auto text-accent-ink underline pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
              >
                Open the item
              </Link>
            </div>
          </header>
          <div className="flex flex-col gap-4">
            {shown.blocks.map((block, index) => {
              const threads = placed?.onBlocks[index]?.threads ?? [];
              return (
                <div key={block.key} className="group/block min-w-0">
                  <div className="flex items-start gap-1">
                    <div data-block-key={block.key} className="min-w-0 flex-1">
                      <Block block={block} images={images} frames={frames} />
                    </div>
                    <BlockMargin ui={ui} blockKey={block.key} threads={threads} />
                  </div>
                  <BlockThreads ui={ui} blockKey={block.key} threads={threads} />
                </div>
              );
            })}
          </div>
        </article>
        {!wide && <section aria-label="Comments">{panel}</section>}
        {!wide && verdict}
      </div>
      {wide && (
        <aside aria-label="Comments" className="w-80 shrink-0">
          {verdict}
          {panel}
        </aside>
      )}
      <span role="status" className="sr-only">
        {ui.message}
      </span>
    </div>
  );
}

/** A block: raw HTML as the text it is, a Mermaid diagram, a chart or an HTML block drawn, anything else as Markdown. */
function Block({
  block,
  images,
  frames,
}: {
  block: DocumentBlock;
  images: (sha: string) => string;
  frames: (key: string) => { address: string; page: string };
}) {
  if (block.kind === "mermaid") return <MermaidDiagram text={block.text} />;
  if (block.kind === "chart") return <ChartBlock text={block.text} />;
  if (block.kind === "frame") return <HtmlFrame text={block.text} {...frames(block.key)} />;
  if (block.kind === "html") {
    return (
      <pre className="overflow-x-auto rounded-lg bg-sunken p-2 font-mono text-[13px] whitespace-pre-wrap">
        {block.text}
      </pre>
    );
  }
  return <Markdown text={block.text} variant="document" images={images} />;
}
