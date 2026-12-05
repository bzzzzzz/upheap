import { Link } from "@tanstack/react-router";
import { useCallback } from "react";

import { apiUrl } from "../api/address";
import { isNotFound, isUnprocessable, type HeapRef } from "../api/client";
import type { DocumentDiff as Diff, DocumentVersion } from "../api/schema";
import { useDocumentComments, useDocumentDiff, useDocumentVersion } from "../api/queries/documents";
import type { UseQueryResult } from "@tanstack/react-query";
import { useItem } from "../api/queries/items";
import { DocumentVerdict } from "../components/DocumentVerdict";
import { BlockMargin, BlockThreads, CommentsPanel, useCommentsUi } from "../components/DocumentComments";
import { placeThreads } from "../components/documentThreads";
import { WIDE, useMedia } from "../components/media";
import { Block, DocumentDiff } from "../components/DocumentDiff";
import { htmlBlockAddress, htmlBlockPage } from "../components/HtmlFrame";
import { NotFound } from "../components/NotFound";
import { RequestId } from "../components/RequestId";

/**
 * One version of a document of an item (ux.md, Documents): its title, who published it and when, a picker of the
 * versions, its blocks in order, and the comments on it. `version` is the one asked for; the latest without it. Raw HTML
 * is shown as text, and every other block as Markdown, so the same sanitising applies as everywhere. With `from`, the
 * blocks are the changes since that version (Show changes).
 */
export function DocumentPage({
  heap,
  item,
  number,
  version,
  from,
  onSearch,
}: {
  heap: HeapRef;
  item: string;
  number: number;
  version: number | undefined;
  /** The version the shown one is compared with, when Show changes is on. */
  from: number | undefined;
  /** Goes to the address with this search: the version, and `from` when Show changes is on. */
  onSearch: (search: { v?: number; from?: number }) => void;
}) {
  const read = useDocumentVersion(heap, item, number, version);
  // Read in parallel with the version: its `to` is the version asked for, not the one that comes back.
  const diff = useDocumentDiff(heap, item, number, from, version);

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

  // A `from` that isn't older than the version, or isn't a version, is an address that names nothing.
  if (diff.data === undefined && (isNotFound(diff.error) || isUnprocessable(diff.error))) {
    return <NotFound heading="This document isn't here" line="It doesn't exist, or you can't see the heap it is in." />;
  }

  return (
    <LoadedDocument
      heap={heap}
      item={item}
      number={number}
      shown={read.data}
      from={from}
      diff={diff}
      onSearch={onSearch}
    />
  );
}

/** The document once its version has been read, with its comments beside it or after it. */
function LoadedDocument({
  heap,
  item,
  number,
  shown,
  from,
  diff,
  onSearch,
}: {
  heap: HeapRef;
  item: string;
  number: number;
  shown: DocumentVersion;
  from: number | undefined;
  diff: UseQueryResult<Diff, Error>;
  onSearch: (search: { v?: number; from?: number }) => void;
}) {
  const comments = useDocumentComments(heap, item, number);
  // A document's images come from its own item's endpoint, and nowhere else.
  const images = useCallback(
    (sha: string) => apiUrl(`/api/v1/teams/${heap.team}/heaps/${heap.heap}/items/${item}/images/${sha}`),
    [heap.team, heap.heap, item],
  );
  // A block's addresses, of a version, so they never change under it.
  const frames = useCallback(
    (key: string, version: number) => ({
      address: htmlBlockAddress(heap, item, number, version, key),
      page: htmlBlockPage(heap, item, number, version, key),
    }),
    [heap, item, number],
  );
  const shownFrames = useCallback((key: string) => frames(key, shown.number), [frames, shown.number]);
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
  // `v` stays out of the address for the latest version, as the picker has it.
  const go = (n: number, compareWith?: number) =>
    onSearch({ ...(n === latest ? {} : { v: n }), ...(compareWith === undefined ? {} : { from: compareWith }) });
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
                  // The view stays on across versions, except on v1, which has nothing older.
                  go(n, from !== undefined && n > 1 ? n - 1 : undefined);
                }}
                className="h-8 cursor-pointer rounded-lg border border-line bg-surface px-2 font-medium text-ink pointer-coarse:h-11"
              >
                {[...versions].reverse().map((summary) => (
                  <option key={summary.number} value={summary.number}>
                    v{summary.number} of {latest}
                  </option>
                ))}
              </select>
              {shown.number > 1 && (
                <span className="inline-flex items-center gap-2">
                  <label className="inline-flex cursor-pointer items-center gap-2 text-ink pointer-coarse:min-h-11">
                    <input
                      type="checkbox"
                      role="switch"
                      checked={from !== undefined}
                      onChange={(e) => go(shown.number, e.target.checked ? shown.number - 1 : undefined)}
                      className="h-5 w-9 shrink-0 cursor-pointer appearance-none rounded-full bg-line-strong outline-none transition-colors checked:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent before:m-0.5 before:block before:h-4 before:w-4 before:rounded-full before:bg-surface before:transition-transform checked:before:translate-x-4"
                    />
                    Show changes
                  </label>
                  {from !== undefined && (
                    <select
                      aria-label="Compare with"
                      value={from}
                      onChange={(e) => go(shown.number, Number(e.target.value))}
                      className="h-8 cursor-pointer rounded-lg border border-line bg-surface px-2 font-medium text-ink pointer-coarse:h-11"
                    >
                      {Array.from({ length: shown.number - 1 }, (_, index) => shown.number - 1 - index).map((n) => (
                        <option key={n} value={n}>
                          since v{n}
                        </option>
                      ))}
                    </select>
                  )}
                </span>
              )}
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
          {from === undefined ? (
            <div className="flex flex-col gap-4">
              {shown.blocks.map((block, index) => {
                const threads = placed?.onBlocks[index]?.threads ?? [];
                return (
                  <div key={block.key} className="group/block min-w-0">
                    <div className="flex items-start gap-1">
                      <div data-block-key={block.key} className="min-w-0 flex-1">
                        <Block block={block} images={images} frames={shownFrames} />
                      </div>
                      <BlockMargin ui={ui} blockKey={block.key} threads={threads} />
                    </div>
                    <BlockThreads ui={ui} blockKey={block.key} threads={threads} />
                  </div>
                );
              })}
            </div>
          ) : (
            <>
              <DiffSummary diff={diff.data} />
              {diff.data !== undefined ? (
                <DocumentDiff
                  key={`${diff.data.from.number}-${diff.data.to.number}`}
                  diff={diff.data}
                  images={images}
                  frames={frames}
                  ui={ui}
                  placed={placed}
                />
              ) : diff.isPending ? (
                <p className="py-8 text-center text-muted">Loading…</p>
              ) : (
                <>
                  <p role="alert" className="py-8 text-center text-overdue-ink">
                    {diff.error?.message}
                  </p>
                  {diff.error && <RequestId error={diff.error} className="justify-center" />}
                </>
              )}
            </>
          )}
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

/** The counts of what changed, then the title if it did (ux.md, Documents, Show changes). */
function DiffSummary({ diff }: { diff: Diff | undefined }) {
  if (diff === undefined) return null;
  const count = (change: "added" | "removed" | "changed") => diff.blocks.filter((b) => b.change === change).length;
  const [added, removed, changed] = [count("added"), count("removed"), count("changed")];
  const since = `since v${diff.from.number}`;
  const titleChanged = diff.from.title !== diff.to.title;
  return (
    <p className="font-mono text-sm whitespace-pre-wrap text-muted">
      {added + removed + changed === 0 ? (
        `No changes ${since}`
      ) : (
        <>
          {added > 0 && <span className="text-added-ink">+{added}</span>}
          {added > 0 && (removed > 0 || changed > 0) && "  "}
          {removed > 0 && <span className="text-removed-ink">−{removed}</span>}
          {removed > 0 && changed > 0 && "  "}
          {changed > 0 && <span>~{changed}</span>} {since}
        </>
      )}
      {titleChanged && ` · Title changed from “${diff.from.title}”`}
    </p>
  );
}
