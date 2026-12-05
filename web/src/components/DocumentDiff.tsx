import { useRef, useState } from "react";

import type { DocumentBlock, DocumentBlockKind, DocumentDiff as Diff, DocumentDiffBlock } from "../api/schema";
import { BlockMargin, BlockThreads, type CommentsUi } from "./DocumentComments";
import type { PlacedThreads, Thread } from "./documentThreads";
import { HtmlFrame } from "./HtmlFrame";
import { ChartBlock } from "./ChartBlock";
import { Markdown } from "./Markdown";
import { MermaidDiagram } from "./MermaidDiagram";
import { TextDiff } from "./TextDiff";
import { useFocusAfterRender } from "./useFocusAfterRender";

/** The address and the page of an HTML block of version `version` of the document. */
export type Frames = (key: string, version: number) => { address: string; page: string };

/** A block: raw HTML as the text it is, a Mermaid diagram, a chart or an HTML block drawn, anything else as Markdown. */
export function Block({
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

/** An unchanged run longer than this many blocks folds. */
const FOLD_OVER = 2;

/** What the column shows, in order: a block, or the button that unfolds a run of unchanged ones. */
type Row =
  { type: "block"; block: DocumentDiffBlock; focusable: boolean } | { type: "fold"; start: number; hidden: number };

/**
 * The rows of the column. A run of unchanged blocks longer than {@link FOLD_OVER} keeps one block at each end that
 * touches a change and folds the rest; `unfolded` holds the index where each run the person opened starts. Nothing
 * folds when nothing changed.
 */
function foldRows(blocks: DocumentDiffBlock[], unfolded: ReadonlySet<number>): Row[] {
  const nothingChanged = blocks.every((block) => block.change === "same");
  const rows: Row[] = [];
  let start = 0;
  while (start < blocks.length) {
    const first = blocks[start];
    if (first?.change !== "same") {
      if (first) rows.push({ type: "block", block: first, focusable: false });
      start += 1;
      continue;
    }
    let end = start;
    while (blocks[end]?.change === "same") end += 1;
    const run = blocks.slice(start, end);
    // A run that touches a change keeps a block next to it; one at the start or the end of the document has one side.
    const head = start > 0 ? 1 : 0;
    const tail = end < blocks.length ? 1 : 0;
    if (nothingChanged || run.length <= FOLD_OVER) {
      rows.push(...run.map((block): Row => ({ type: "block", block, focusable: false })));
    } else if (unfolded.has(start)) {
      rows.push(...run.map((block, index): Row => ({ type: "block", block, focusable: index === head })));
    } else {
      rows.push(...run.slice(0, head).map((block): Row => ({ type: "block", block, focusable: false })));
      rows.push({ type: "fold", start, hidden: run.length - head - tail });
      rows.push(...run.slice(run.length - tail).map((block): Row => ({ type: "block", block, focusable: false })));
    }
    start = end;
  }
  return rows;
}

const TEXT_KINDS: DocumentBlockKind[] = ["heading", "paragraph", "list", "table", "code", "quote", "rule", "html"];

const SIGN = {
  added: { sign: "+", label: "added", className: "text-added-ink" },
  removed: { sign: "−", label: "removed", className: "text-removed-ink" },
  changed: { sign: "~", label: "changed", className: "text-muted" },
} as const;

/** All the words of a block in one colour, over Markdown's own. */
const ADDED_WORDS = "text-added-ink **:text-added-ink!";
const REMOVED_WORDS = "text-removed-ink line-through **:text-removed-ink! **:line-through";

/** What a changed block's old side is called on the button that shows it. */
function oldSideName(kind: DocumentBlockKind): string {
  if (kind === "mermaid") return "diagram";
  if (kind === "chart") return "chart";
  if (kind === "frame") return "HTML";
  return "text";
}

/**
 * The blocks of a diff in the column (ux.md, Documents, Show changes): each marked in a gutter, unchanged runs folded,
 * and comments on every block of the newer version. Its state, which runs are unfolded and which old sides are shown,
 * lasts while the diff does, so the caller keys it by the diff's versions.
 */
export function DocumentDiff({
  diff,
  images,
  frames,
  ui,
  placed,
}: {
  diff: Diff;
  images: (sha: string) => string;
  frames: Frames;
  ui: CommentsUi;
  placed: PlacedThreads | undefined;
}) {
  const [unfolded, setUnfolded] = useState<ReadonlySet<number>>(new Set());
  const [oldShown, setOldShown] = useState<ReadonlySet<string>>(new Set());
  const column = useRef<HTMLDivElement>(null);
  const focusAfterRender = useFocusAfterRender();
  const threads = new Map<string, Thread[]>(placed?.onBlocks.map((on) => [on.block.key, on.threads]));
  const framesTo = (key: string) => frames(key, diff.to.number);
  const framesFrom = (key: string) => frames(key, diff.from.number);
  const rows = foldRows(diff.blocks, unfolded);

  return (
    <div ref={column} className="flex flex-col gap-4">
      {rows.map((row) => {
        if (row.type === "fold") {
          const first = diff.blocks[row.start + (row.start > 0 ? 1 : 0)];
          return (
            <button
              key={`fold-${row.start}`}
              type="button"
              onClick={() => {
                setUnfolded((current) => new Set(current).add(row.start));
                focusAfterRender(() => column.current?.querySelector<HTMLElement>(`[data-diff-row="${first?.key}"]`));
              }}
              className="self-start rounded-sm pl-5 text-sm text-muted underline outline-none hover:text-ink focus-visible:outline-2 focus-visible:outline-accent pointer-coarse:min-h-11"
            >
              … {row.hidden} unchanged {row.hidden === 1 ? "block" : "blocks"}
            </button>
          );
        }
        const { block, focusable } = row;
        const mark = block.change === "same" ? undefined : SIGN[block.change];
        const blockThreads = threads.get(block.key) ?? [];
        const commentable = block.change !== "removed";
        const oldSide = block.change === "changed" ? block.old : null;
        const showOld = oldShown.has(block.key);
        return (
          <div
            key={block.key}
            data-diff-row={block.key}
            tabIndex={focusable ? -1 : undefined}
            className="group/block min-w-0 outline-none"
          >
            <div className="flex items-start gap-1">
              <span aria-hidden className={`w-4 shrink-0 font-mono font-semibold ${mark?.className ?? ""}`}>
                {mark?.sign}
              </span>
              <div data-block-key={block.key} className="min-w-0 flex-1">
                {mark && <span className="sr-only">{mark.label}</span>}
                {block.change === "added" && (
                  <div className={ADDED_WORDS}>
                    <Block block={block} images={images} frames={framesTo} />
                  </div>
                )}
                {block.change === "removed" && (
                  <div className={REMOVED_WORDS}>
                    <Block block={block} images={images} frames={framesFrom} />
                  </div>
                )}
                {block.change === "same" && <Block block={block} images={images} frames={framesTo} />}
                {block.change === "changed" && (
                  <>
                    {oldSide === null || (TEXT_KINDS.includes(block.kind) && TEXT_KINDS.includes(oldSide.kind)) ? (
                      <ChangedText block={block} />
                    ) : (
                      <div className="flex flex-col gap-2">
                        <Block block={block} images={images} frames={framesTo} />
                        <button
                          type="button"
                          aria-expanded={showOld}
                          onClick={() =>
                            setOldShown((current) => {
                              const next = new Set(current);
                              if (!next.delete(block.key)) next.add(block.key);
                              return next;
                            })
                          }
                          className="self-start rounded-sm text-sm text-muted underline outline-none hover:text-ink focus-visible:outline-2 focus-visible:outline-accent pointer-coarse:min-h-11"
                        >
                          {showOld ? "Hide" : "Show"} v{diff.from.number}&apos;s {oldSideName(oldSide.kind)}
                        </button>
                        {showOld && <Block block={oldSide} images={images} frames={framesFrom} />}
                      </div>
                    )}
                  </>
                )}
              </div>
              {commentable && <BlockMargin ui={ui} blockKey={block.key} threads={blockThreads} />}
            </div>
            {commentable && <BlockThreads ui={ui} blockKey={block.key} threads={blockThreads} />}
          </div>
        );
      })}
    </div>
  );
}

/** A changed block of text on both sides: the word diff, or when there is none, the old source struck through, then the new. */
function ChangedText({ block }: { block: DocumentDiffBlock }) {
  if (block.words) {
    return (
      <div className="break-words whitespace-pre-wrap">
        <TextDiff diff={block.words} />
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-2 break-words">
      <del className="whitespace-pre-wrap text-removed-ink line-through">{block.old?.text}</del>
      <ins className="whitespace-pre-wrap text-added-ink no-underline">{block.text}</ins>
    </div>
  );
}
