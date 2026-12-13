import { useState, type ReactNode } from "react";
import { Button } from "react-aria-components";

import type { HeapRef } from "../api/client";
import type { DocumentBlock, DocumentComment, DocumentCommentAdded } from "../api/schema";
import { useAddDocumentComment, useAddDocumentReply } from "../api/queries/documents";
import { useMe } from "../api/queries/me";
import { AgentMark } from "./AuditHistory";
import { compactButtonClass } from "./buttons";
import { chartTitle } from "./ChartBlock";
import { htmlTitle } from "./fence";
import { commentCount, type PlacedThreads, type Thread } from "./documentThreads";
import { itemProblem } from "./itemProblems";
import { focusClass } from "./ItemQuestions";
import { LazyMarkdownEditor } from "./LazyMarkdownEditor";
import { Markdown } from "./Markdown";
import { RequestId } from "./RequestId";
import { Saving } from "./Saving";
import { sectionHeadingClass } from "./sectionHeading";
import { useFocusAfterRender } from "./useFocusAfterRender";

/**
 * What the pieces of a document's comments share (ux.md, Documents): which document and version are shown, whether the
 * forms are offered, which forms are open and which blocks have their threads opened (narrow screens), and the polite
 * status. A form is named `doc`, `block:<key>` or `reply:<root number>`, and the control that opens it has the id
 * `open-<name>`, which is where Cancel and a sent reply return focus to.
 */
export type CommentsUi = ReturnType<typeof useCommentsUi>;

export function useCommentsUi(args: {
  heap: HeapRef;
  item: string;
  number: number;
  /** The version shown, which new comments on blocks are made on. */
  version: number;
  canComment: boolean;
  wide: boolean;
}) {
  const [forms, setForms] = useState<ReadonlySet<string>>(new Set());
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const [message, say] = useState("");
  const focusAfterRender = useFocusAfterRender();
  const toggled = (set: ReadonlySet<string>, name: string, on: boolean) => {
    const next = new Set(set);
    if (on) next.add(name);
    else next.delete(name);
    return next;
  };
  return {
    ...args,
    forms,
    expanded,
    message,
    say,
    openForm: (name: string) => setForms((set) => toggled(set, name, true)),
    closeForm: (name: string) => setForms((set) => toggled(set, name, false)),
    setExpanded: (key: string, on: boolean) => setExpanded((set) => toggled(set, key, on)),
    /** Moves focus to the element with `id` once the render that closes a form or adds a thread has landed. */
    focusId: (id: string) => focusAfterRender(() => document.getElementById(id)),
  };
}

/** The element a thread is, which the margin's count button and a new thread take focus to. */
const threadId = (number: number) => `thread-${number}`;

/** A comment: its author (an agent's tinted and named as on an item), when, the version when it isn't the shown one, and its text. */
function CommentCard({
  comment,
  ui,
  hideVersion = false,
  reply = false,
}: {
  comment: DocumentComment;
  ui: CommentsUi;
  hideVersion?: boolean;
  reply?: boolean;
}) {
  const { data: me } = useMe();
  const name = comment.created_by?.display_name ?? "Someone";
  const own = comment.created_by != null && comment.created_by.id === me?.user.id;
  return (
    <li
      className={`flex flex-col gap-1 rounded-lg border px-3 py-2 ${reply ? "ml-4" : ""} ${comment.run_id ? "border-agent/30 bg-agent-soft/50" : "border-line bg-sunken"}`}
    >
      <p className="text-xs text-muted">
        {comment.run_id ? (
          <AgentMark runId={comment.run_id} at={null} who={own ? "Your agent" : `${name}'s agent`} />
        ) : (
          <span className="font-semibold text-ink">{name}</span>
        )}{" "}
        · {comment.created_label}
        {!hideVersion && comment.version !== ui.version && ` · v${comment.version}`}
      </p>
      <Markdown text={comment.body} />
    </li>
  );
}

/** The form for a comment or a reply: the editor, a primary button and Cancel, with the server's refusal under it. */
function CommentForm({
  ui,
  name,
  label,
  submitLabel,
  pending,
  error,
  post,
  afterAdding,
}: {
  ui: CommentsUi;
  name: string;
  label: string;
  submitLabel: string;
  pending: boolean;
  error: Error | null;
  post: (body: string, onSuccess: (added: DocumentCommentAdded) => void) => void;
  /** The id of what takes focus once the comment is in. */
  afterAdding: (added: DocumentCommentAdded) => string;
}) {
  // The draft is this form's own, so a refetch of the comments never touches what is typed. It goes with the form once
  // the server has taken the comment.
  const [draft, setDraft] = useState("");
  const send = () => {
    if (draft.trim() === "" || pending) return;
    ui.say("");
    post(draft, (added) => {
      ui.closeForm(name);
      ui.say("Comment added");
      ui.focusId(afterAdding(added));
    });
  };
  return (
    <form
      className="flex flex-col gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        send();
      }}
    >
      <LazyMarkdownEditor
        aria-label={label}
        placeholder={label}
        autoFocus
        value={draft}
        onChange={setDraft}
        onSubmit={send}
        className="min-h-14 w-full rounded-lg border border-line bg-surface focus-within:border-accent"
      />
      {error && (
        <>
          <p role="alert" className="text-sm text-overdue-ink">
            {itemProblem(error)}
          </p>
          <RequestId error={error} />
        </>
      )}
      <div className="flex justify-end gap-2">
        <Button
          onPress={() => {
            ui.closeForm(name);
            ui.focusId(`open-${name}`);
          }}
          className={`${compactButtonClass.quiet} ${focusClass}`}
        >
          Cancel
        </Button>
        <Button
          type="submit"
          isPending={pending}
          isDisabled={draft.trim() === ""}
          className={`${compactButtonClass.primary} ${focusClass}`}
        >
          <Saving pending={pending} />
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}

/** The form for a new thread on `block` of the shown version, or on the whole document when `block` is null. */
function NewThreadForm({ ui, block }: { ui: CommentsUi; block: string | null }) {
  const add = useAddDocumentComment(ui.heap, ui.item, ui.number);
  return (
    <CommentForm
      ui={ui}
      name={block === null ? "doc" : `block:${block}`}
      label={block === null ? "Comment on the document" : "Comment on this block"}
      submitLabel="Comment"
      pending={add.isPending}
      error={add.error}
      post={(body, onSuccess) => {
        add.mutate(
          { body, version: ui.version, block },
          {
            onSuccess: (added) => {
              // A narrow screen shows a block's threads only when opened, and the new one takes focus.
              if (block !== null) ui.setExpanded(block, true);
              onSuccess(added);
            },
          },
        );
      }}
      afterAdding={(added) => threadId(added.added)}
    />
  );
}

function ReplyForm({ ui, root }: { ui: CommentsUi; root: number }) {
  const reply = useAddDocumentReply(ui.heap, ui.item, ui.number);
  return (
    <CommentForm
      ui={ui}
      name={`reply:${root}`}
      label="Reply"
      submitLabel="Reply"
      pending={reply.isPending}
      error={reply.error}
      post={(body, onSuccess) => reply.mutate({ comment: root, body }, { onSuccess })}
      afterAdding={() => `open-reply:${root}`}
    />
  );
}

/** A thread: the root, its replies in number order, and a Reply button with its form when comments are offered. */
function ThreadView({
  ui,
  thread,
  above,
  hideRootVersion = false,
}: {
  ui: CommentsUi;
  thread: Thread;
  /** What heads the thread: a quote of its block. */
  above?: ReactNode;
  /** The head already names the version the root was made on. */
  hideRootVersion?: boolean;
}) {
  const { root } = thread;
  const name = `reply:${root.number}`;
  return (
    <li
      id={threadId(root.number)}
      tabIndex={-1}
      className="flex flex-col gap-2 rounded-lg border border-line p-2 outline-none focus-visible:outline-2 focus-visible:outline-accent"
    >
      {above}
      <ul className="flex flex-col gap-2">
        <CommentCard comment={root} ui={ui} hideVersion={hideRootVersion} />
        {thread.replies.map((reply) => (
          <CommentCard key={reply.number} comment={reply} ui={ui} reply />
        ))}
      </ul>
      {ui.canComment && (
        <Button
          id={`open-${name}`}
          onPress={() => ui.openForm(name)}
          className={`${compactButtonClass.quiet} ${focusClass} self-start`}
        >
          Reply
        </Button>
      )}
      {ui.forms.has(name) && <ReplyForm ui={ui} root={root.number} />}
    </li>
  );
}

const Quote = ({ text, lines }: { text: string; lines: 1 | 3 }) => (
  <p className={`${lines === 1 ? "line-clamp-1" : "line-clamp-3"} text-xs break-words whitespace-pre-line text-muted`}>
    {text}
  </p>
);

/** What a thread's quote shows for a chart block: `Chart: <title>`, or `Chart`. */
function chartHeading(text: string): string {
  let title: string | undefined;
  try {
    title = chartTitle(text);
  } catch {
    // An earlier version's text may be a code block that was never checked.
  }
  return title ? `Chart: ${title}` : "Chart";
}

/** Whether a block's text is a `chart` fence: its first line's info word is `chart`. */
function isChartFence(text: string): boolean {
  return /^\s*(`{3,}|~{3,})\s*chart(\s|$)/i.test(text.split("\n")[0] ?? "");
}

/** The line a thread's quote starts with: a chart's or an HTML block's heading, otherwise the block's first line with text. */
function quoteLine(block: DocumentBlock): string {
  if (block.kind === "chart") return chartHeading(block.text);
  if (block.kind === "frame") {
    const title = htmlTitle(block.text);
    return title ? `HTML: ${title}` : "HTML block";
  }
  return (block.text.split("\n").find((line) => line.trim() !== "") ?? "").trim();
}

/** A thread on a block of the shown version, in the rail, with a short quote of the block so it reads on its own. */
function BlockThreadView({ ui, thread, block }: { ui: CommentsUi; thread: Thread; block: DocumentBlock }) {
  return <ThreadView ui={ui} thread={thread} above={<Quote text={quoteLine(block)} lines={1} />} />;
}

/** A thread on a block the shown version doesn't have: the version it was made on and that block's text there. */
function OtherVersionThreadView({ ui, thread }: { ui: CommentsUi; thread: Thread }) {
  return (
    <ThreadView
      ui={ui}
      thread={thread}
      hideRootVersion
      above={
        <div className="flex flex-col gap-0.5 border-l-2 border-line pl-2">
          <p className="text-xs font-semibold text-ink-soft">v{thread.root.version}</p>
          <Quote
            text={
              isChartFence(thread.root.block_text ?? "")
                ? chartHeading(thread.root.block_text ?? "")
                : (thread.root.block_text ?? "")
            }
            lines={3}
          />
        </div>
      }
    />
  );
}

/**
 * The threads that aren't on a block of the shown version, with what adds one on the document: on a wide screen in the
 * rail, which also has the block threads, and on a narrow one after the document. While the comments load there is
 * nothing but the heading.
 */
export function CommentsPanel({
  ui,
  placed,
  total,
  failed,
  withBlocks,
}: {
  ui: CommentsUi;
  /** `undefined` while the comments load. */
  placed: PlacedThreads | undefined;
  total: number;
  failed: Error | null;
  /** The rail has the threads on blocks; a narrow screen has them under their blocks. */
  withBlocks: boolean;
}) {
  const blocks = withBlocks ? (placed?.onBlocks ?? []).filter(({ threads }) => threads.length > 0) : [];
  return (
    <div className="flex flex-col gap-3">
      <h2 className={sectionHeadingClass}>{total > 0 ? `Comments ${total}` : "Comments"}</h2>
      {failed && (
        <>
          <p role="alert" className="text-sm text-overdue-ink">
            {failed.message}
          </p>
          <RequestId error={failed} />
        </>
      )}
      {placed && (
        <>
          {ui.canComment && (
            <Button
              id="open-doc"
              onPress={() => ui.openForm("doc")}
              className={`${compactButtonClass.bordered} ${focusClass} self-start`}
            >
              Comment on the document
            </Button>
          )}
          {ui.forms.has("doc") && <NewThreadForm ui={ui} block={null} />}
          {placed.onDocument.length > 0 && (
            <Section heading="On the document">
              {placed.onDocument.map((thread) => (
                <ThreadView key={thread.root.number} ui={ui} thread={thread} />
              ))}
            </Section>
          )}
          {blocks.length > 0 && (
            <ul className="flex flex-col gap-2">
              {blocks.flatMap(({ block, threads }) =>
                threads.map((thread) => (
                  <BlockThreadView key={thread.root.number} ui={ui} thread={thread} block={block} />
                )),
              )}
            </ul>
          )}
          {placed.onOtherVersions.length > 0 && (
            <Section heading="On other versions">
              {placed.onOtherVersions.map((thread) => (
                <OtherVersionThreadView key={thread.root.number} ui={ui} thread={thread} />
              ))}
            </Section>
          )}
        </>
      )}
    </div>
  );
}

function Section({ heading, children }: { heading: string; children: ReactNode }) {
  return (
    <section aria-label={heading} className="flex flex-col gap-2">
      <h3 className={sectionHeadingClass}>{heading}</h3>
      <ul className="flex flex-col gap-2">{children}</ul>
    </section>
  );
}

const marginButtonClass = `inline-flex size-6 items-center justify-center rounded-full text-xs font-medium pointer-coarse:size-11 ${focusClass}`;

/**
 * The control at a block's right edge: the count of comments in its threads, when it has any, and a `+` that opens a
 * field for a new thread on it. The count scrolls the block's first thread in the rail into view and focuses it on a
 * wide screen, and opens the threads under the block on a narrow one. A `+` shows on hover or focus within the block
 * with a mouse, and always, quietly, under a finger; it is reachable by Tab either way.
 */
export function BlockMargin({ ui, blockKey, threads }: { ui: CommentsUi; blockKey: string; threads: Thread[] }) {
  const count = commentCount(threads);
  const open = ui.expanded.has(blockKey);
  const plus = ui.canComment && (ui.wide || count === 0);
  return (
    <div className="flex w-6 shrink-0 flex-col items-center gap-1 pointer-coarse:w-11">
      {count > 0 && (
        <Button
          aria-label={`${count} ${count === 1 ? "comment" : "comments"} on this block`}
          aria-expanded={ui.wide ? undefined : open}
          aria-controls={ui.wide ? undefined : `block-threads-${blockKey}`}
          onPress={() => {
            if (!ui.wide) return ui.setExpanded(blockKey, !open);
            const target = document.getElementById(threadId(threads[0]?.root.number ?? 0));
            target?.scrollIntoView({ block: "nearest" });
            target?.focus();
          }}
          className={`${marginButtonClass} bg-accent-soft text-accent-ink`}
        >
          {count}
        </Button>
      )}
      {plus && (
        <Button
          id={`open-block:${blockKey}`}
          aria-label="Comment on this block"
          onPress={() => ui.openForm(`block:${blockKey}`)}
          className={`${marginButtonClass} text-muted opacity-0 group-focus-within/block:opacity-100 group-hover/block:opacity-100 hover:text-ink pointer-coarse:opacity-60`}
        >
          +
        </Button>
      )}
    </div>
  );
}

/**
 * Under a block: on a narrow screen its threads, once its count has opened them, with **Comment on this block**; on
 * every width the new-thread form, when it is open.
 */
export function BlockThreads({ ui, blockKey, threads }: { ui: CommentsUi; blockKey: string; threads: Thread[] }) {
  const inline = !ui.wide && ui.expanded.has(blockKey);
  const name = `block:${blockKey}`;
  return (
    <>
      {inline && (
        <div id={`block-threads-${blockKey}`} className="mt-2 flex flex-col gap-2">
          <ul className="flex flex-col gap-2">
            {threads.map((thread) => (
              <ThreadView key={thread.root.number} ui={ui} thread={thread} />
            ))}
          </ul>
          {ui.canComment && (
            <Button
              id={`open-${name}`}
              onPress={() => ui.openForm(name)}
              className={`${compactButtonClass.quiet} ${focusClass} self-start`}
            >
              Comment on this block
            </Button>
          )}
        </div>
      )}
      {ui.forms.has(name) && (
        <div className="mt-2">
          <NewThreadForm ui={ui} block={blockKey} />
        </div>
      )}
    </>
  );
}
