import { ChevronRight } from "lucide-react";
import { Link } from "@tanstack/react-router";
import { Fragment, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Button, Checkbox, CheckboxGroup, Label, Radio, RadioGroup, TextArea, TextField } from "react-aria-components";

import { ApiProblem, type HeapRef } from "../api/client";
import type { Item, Question, QuestionReplyRequest, WaitingStuck } from "../api/schema";
import { useAskQuestion, useReplyToQuestion } from "../api/queries/questions";
import { AskQuestion } from "./AskQuestion";
import { BlockerGoneRow, blockerGoneWord, type GoneBlocker } from "./BlockerGoneRow";
import { compactButtonClass } from "./buttons";
import { itemProblem } from "./itemProblems";
import { GOAL_LABELS, isClosed } from "./labels";
import { LinkedText } from "./LinkedText";
import { Markdown } from "./Markdown";
import { proposalSummary } from "./proposalSummary";
import { StuckRow } from "./StuckRow";
import { useToast } from "./UndoToast";
import { useFocusAfterRender } from "./useFocusAfterRender";
import { useUserNameAtStart } from "./userName";
import { RequestId } from "./RequestId";
import { Saving } from "./Saving";
import { sectionHeadingClass } from "./sectionHeading";

export const focusClass = "outline-none data-[focus-visible]:outline-2 data-[focus-visible]:outline-accent";
const detailsButtonClass = `-ml-1 flex min-h-9 items-center gap-1 self-start rounded-lg px-1 text-sm text-ink-soft hover:text-ink ${focusClass} pointer-coarse:min-h-11`;
export const fieldClass =
  "field-sizing-content min-h-14 w-full rounded-lg border border-line bg-surface px-2 py-1.5 text-base outline-none focus:border-accent";
export const labelClass = "text-xs font-medium text-ink-soft";
export const pickClass = `group flex min-h-9 items-center gap-2 text-base ${focusClass} pointer-coarse:min-h-11`;
export const pickBoxClass =
  "flex size-5 shrink-0 items-center justify-center border border-line-strong bg-surface group-data-[focus-visible]:outline-2 group-data-[focus-visible]:outline-accent group-data-[selected]:border-ink group-data-[selected]:bg-ink";

export const isClosedMeanwhile = (error: Error) => error instanceof ApiProblem && error.code === "item_closed";

/** The id of a question's short text, which its controls are described by. */
const textId = (itemId: string, question: Question) => `question-text-${itemId}-${question.number}`;

/** The replies that mean the question is answered already, so the item is fetched again and the row leaves. */
export const isAnsweredMeanwhile = (error: Error) =>
  error instanceof ApiProblem && (error.code === "version_conflict" || error.code === "question_answered");

/** "Question", "Question · pick any" or "Request": what the question is. */
export function kindWord(question: Question) {
  if (question.kind === "review") return `Review, round ${question.review?.round ?? 1}`;
  if (question.kind === "document_review") return `Document review, round ${question.review?.round ?? 1}`;
  if (question.kind === "done_proposal") return "Ready to close";
  return `${question.kind === "request" ? "Request" : "Question"}${question.many ? " · pick any" : ""}`;
}

/** "Question", "Question · pick any", "Request", then the step it names. */
function kindLine(item: Item, question: Question) {
  const parts = [kindWord(question)];
  if (question.step !== null && question.step !== undefined) {
    const title = item.steps?.find((step) => step.number === question.step)?.title;
    parts.push(title ? `step “${title}”` : `step ${question.step}`);
  }
  return parts.join(" · ");
}

/** A review's link, which opens the work in a new tab, and its piece when that isn't the link itself. */
function ReviewLink({ question }: { question: Question }) {
  const review = question.review;
  if (question.kind !== "review" || !review) return null;
  return (
    <>
      <a
        href={review.link}
        target="_blank"
        rel="noopener noreferrer"
        aria-label={`Open the work: ${review.link}`}
        className={`text-sm break-all text-accent-ink underline underline-offset-2 outline-none focus-visible:outline-2 focus-visible:outline-accent self-start pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center`}
      >
        ↗ {review.link.replace(/^https?:\/\//, "")}
      </a>
      {review.piece !== review.link && <p className="text-xs break-words text-muted">Piece: {review.piece}</p>}
    </>
  );
}

/** `d1` as the document's segment of its page's address. */
const documentSegment = (number: number) => `d${number}`;

/**
 * The document a question points at, as `k3x9a.d1` linking to its page; a document review also names the version it
 * asks about, as `k3x9a.d1 · v2`.
 */
function DocumentLink({ heapRef, itemKey, question }: { heapRef: HeapRef; itemKey: string; question: Question }) {
  const document = question.document;
  if (!document) return null;
  return (
    <p className="text-sm break-words">
      <Link
        to="/teams/$team/heaps/$heap/items/$item/$document"
        params={{ ...heapRef, item: itemKey, document: documentSegment(document.number) }}
        search={document.version ? { v: document.version } : {}}
        className="font-mono text-accent-ink underline underline-offset-2 outline-none focus-visible:outline-2 focus-visible:outline-accent pointer-coarse:inline-flex pointer-coarse:min-h-11 pointer-coarse:items-center"
      >
        {itemKey}.{documentSegment(document.number)}
      </Link>
      {document.version ? <span className="font-mono text-muted"> · v{document.version}</span> : null}
    </p>
  );
}

/** A button that folds `children` open under it. */
function Disclosure({ label, children }: { label: string; children: ReactNode }) {
  const [shown, setShown] = useState(false);
  return (
    <>
      <Button
        onPress={() => setShown((current) => !current)}
        aria-expanded={shown}
        data-details=""
        className={detailsButtonClass}
      >
        <ChevronRight
          aria-hidden="true"
          className={`size-3.5 transition-transform motion-reduce:transition-none ${shown ? "rotate-90" : ""}`}
        />
        {label}
      </Button>
      {shown && children}
    </>
  );
}

/**
 * A question's head line, its short text and its details behind a disclosure: what every row shows. `context`, for a
 * row that sits away from its item, is folded under the details, or alone as "Context" when there are none.
 */
function QuestionHead({
  heapRef,
  itemId,
  itemKey,
  line,
  question,
  context,
  summary,
}: {
  heapRef: HeapRef;
  itemId: string;
  itemKey: string;
  line: ReactNode;
  question: Question;
  context?: ReactNode;
  /** A done proposal's summary line: its steps and reviews, when they are known. */
  summary?: string | null;
}) {
  const details = question.details ? <Markdown text={question.details} className="text-ink-soft" /> : null;
  let folded: ReactNode = null;
  if (details && context) {
    folded = (
      <Disclosure label="Details">
        {details}
        <Disclosure label="Context">{context}</Disclosure>
      </Disclosure>
    );
  } else if (details) {
    folded = <Disclosure label="Details">{details}</Disclosure>;
  } else if (context) {
    folded = <Disclosure label="Context">{context}</Disclosure>;
  }
  return (
    <>
      {line}
      <p id={textId(itemId, question)} className="text-base leading-snug font-semibold break-words">
        <LinkedText text={question.text} />
      </p>
      <ReviewLink question={question} />
      <DocumentLink heapRef={heapRef} itemKey={itemKey} question={question} />
      {question.kind === "done_proposal" && summary && <p className="text-xs text-muted">{summary}</p>}
      {folded}
    </>
  );
}

/** The stuck row an item shows in Waits for you, from its turn, or none when its turn isn't stuck. */
function stuckOf(item: Item): WaitingStuck | null {
  const turn = item.turn;
  if (!turn?.stuck || isClosed(item.state)) return null;
  return {
    failed_runs: turn.failed_runs,
    reason: turn.stuck_reason ?? null,
    goal: turn.goal,
    allowed_actions: item.allowed_actions.filter((action) => action === "retry" || action === "take_back"),
  };
}

/** The gone-blocker row an item shows in Waits for you, or none while its blocker holds it (or it has none). */
function blockerGoneOf(item: Item): GoneBlocker | null {
  // A blocker in another team is never named: the item has a gone blocker and no blocker item.
  if (item.state !== "blocked" || !item.blocker_gone) return null;
  return {
    item: item.blocked_by ?? null,
    gone: item.blocker_gone,
    allowed_actions: item.allowed_actions.filter((action) => action === "change_state"),
  };
}

/**
 * What an item is waiting for the person to answer (ux.md, The item): the open questions and the item's stuck turn,
 * when it has one, which sit in Waits for you at the top. The two share what a
 * reply or a retry leaves to say, and where focus goes next, so it is kept here, by the item, for both to use. Both
 * show only while the item is open: closing withdraws its open questions, which {@link AnsweredQuestions} lists.
 */
export function useItemWaits(item: Item) {
  const closed = isClosed(item.state);
  const open = closed ? [] : (item.questions ?? []).filter((question) => question.state === "open");
  // The id of the open questions' list, found by id because the hook's result is passed around and a ref isn't.
  const listId = useId();
  const [message, setMessage] = useState("");
  const [elsewhere, setElsewhere] = useState<string[]>([]);
  // The stuck turn was taken back or retried by someone else first.
  const [stuckChanged, setStuckChanged] = useState(false);
  // Replies refused because the item was closed meanwhile, with the comment that was lost, to copy.
  const [refused, setRefused] = useState<{ text: string; comment: string | null }[]>([]);
  // The number of the question just replied to: once its row has left, focus goes on to the next one.
  const repliedTo = useRef<number | null>(null);
  const stuck = stuckOf(item);
  const blocker = blockerGoneOf(item);
  // Set when the stuck or gone-blocker row was acted on here: once it has left, focus goes to the item, as there is
  // no next row.
  const actedOnStuck = useRef(false);

  useEffect(() => {
    if (!actedOnStuck.current || stuck || blocker) return;
    actedOnStuck.current = false;
    const active = document.activeElement;
    if (active && active !== document.body && active.isConnected) return;
    document.querySelector<HTMLElement>("[data-item-pane]")?.focus();
  });

  useEffect(() => {
    const after = repliedTo.current;
    if (after === null || open.some((question) => question.number === after)) return;
    repliedTo.current = null;
    const next = open.find((question) => question.number > after) ?? open[0];
    // Only when the focus was lost with the row; if the person has moved on, it stays where they put it.
    const active = document.activeElement;
    if (active && active !== document.body && active.isConnected) return;
    const first = next
      ? firstControl(document.getElementById(listId), next.number)
      : document.querySelector<HTMLElement>("[data-item-pane]");
    first?.focus();
  });

  const replied = (question: Question) => {
    repliedTo.current = question.number;
    setElsewhere([]);
    setRefused([]);
    setMessage(`Replied to “${question.text}”.`);
  };
  const repliedElsewhere = (question: Question) => {
    repliedTo.current = question.number;
    setElsewhere((current) => [...current, question.text]);
  };
  const refusedReply = (question: Question, comment: string | null) => {
    repliedTo.current = question.number;
    setRefused((current) => [...current, { text: question.text, comment }]);
  };
  const retried = () => {
    actedOnStuck.current = true;
    setStuckChanged(false);
    setMessage(`Retried “${item.title}”.`);
  };
  const tookBack = () => {
    actedOnStuck.current = true;
    setStuckChanged(false);
    setMessage(`Took back “${item.title}”.`);
  };
  const unblocked = () => {
    actedOnStuck.current = true;
    setStuckChanged(false);
    setMessage(`Unblocked “${item.title}”.`);
  };

  return {
    closed,
    open,
    stuck,
    blocker,
    listId,
    message,
    elsewhere,
    refused,
    stuckChanged,
    setStuckChanged,
    replied,
    repliedElsewhere,
    refusedReply,
    retried,
    tookBack,
    unblocked,
  };
}

export type ItemWaits = ReturnType<typeof useItemWaits>;

/** The first control of the open question numbered `number` in `list`: a reply's first input or button. */
function firstControl(list: HTMLElement | null, number: number) {
  return list?.querySelector<HTMLElement>(
    `[data-question="${number}"] :is(input, textarea, button):not([data-details]):not(:disabled)`,
  );
}

/**
 * Skip to details: scrolls the item's fields to the top of the pane and focuses the first of them, or the fields
 * themselves when none can be edited, so a screen reader hears their label. Found from the pressed button, as the
 * fields are drawn by the pane, not here.
 */
function skipToDetails(from: Element) {
  const fields = from.closest("[data-item-pane]")?.querySelector<HTMLElement>("[data-item-fields]");
  if (!fields) return;
  fields.scrollIntoView({ block: "start" });
  (fields.querySelector<HTMLElement>("button:not(:disabled)") ?? fields).focus({ preventScroll: true });
}

/**
 * Waits for you, the one tinted, outlined block at the top of the item (ux.md, The item): the gone blocker, when it
 * has one, with Unblock, the stuck turn, when it has one, with Retry and Take back, then the open questions with
 * their reply controls, under a line saying how many wait, with Skip to details on its right. It stays mounted when
 * empty, for the live message after the last reply and the notes about a row someone else dealt with.
 */
export function WaitsForYou({ heapRef, item, waits }: { heapRef: HeapRef; item: Item; waits: ItemWaits }) {
  const { open, stuck, blocker } = waits;
  return (
    <>
      <span role="status" className="sr-only">
        {waits.message}
      </span>
      {(blocker || stuck || open.length > 0) && (
        <section
          aria-label="Waits for you"
          className="flex flex-col gap-1.5 rounded-xl border-2 border-accent bg-accent/10 p-3"
        >
          <h3 className="text-sm font-semibold text-accent-ink">Waits for you</h3>
          <div className="flex flex-col divide-y divide-accent/30">
            {blocker && (
              <ul className="py-3 first:pt-0 last:pb-0">
                <BlockerGoneRow
                  heapRef={heapRef}
                  item={item}
                  blocker={blocker}
                  line={<p className="text-xs text-muted">{blockerGoneWord(blocker.gone)}</p>}
                  onUnblocked={waits.unblocked}
                  onElsewhere={() => waits.setStuckChanged(true)}
                />
              </ul>
            )}
            {stuck && (
              <ul className="py-3 first:pt-0 last:pb-0">
                <StuckRow
                  heapRef={heapRef}
                  item={item}
                  stuck={stuck}
                  line={<p className="text-xs text-muted">Stuck · going to: {GOAL_LABELS[stuck.goal]}</p>}
                  onRetried={waits.retried}
                  onTakenBack={waits.tookBack}
                  onElsewhere={() => waits.setStuckChanged(true)}
                />
              </ul>
            )}
            {open.length > 0 && (
              <div
                role="group"
                aria-label="Open questions"
                data-open-questions=""
                tabIndex={-1}
                className="flex flex-col py-3 outline-none first:pt-0 last:pb-0"
              >
                <div className="flex items-center justify-between gap-3">
                  <p className="text-sm">
                    {open.length === 1 ? "1 question waits for you" : `${open.length} questions wait for you`}
                  </p>
                  <Button
                    onPress={(event) => skipToDetails(event.target)}
                    className={`${compactButtonClass.quiet} shrink-0 ${focusClass}`}
                  >
                    Skip to details ↓
                  </Button>
                </div>
                <ul id={waits.listId} className="mt-2 flex flex-col divide-y divide-accent/30">
                  {open.map((question) => (
                    <QuestionRow
                      key={question.number}
                      heapRef={heapRef}
                      item={item}
                      line={<p className="text-xs text-muted">{kindLine(item, question)}</p>}
                      question={question}
                      summary={question.kind === "done_proposal" ? proposalSummary(item) : undefined}
                      title={item.title}
                      onReplied={waits.replied}
                      onElsewhere={waits.repliedElsewhere}
                      onRefused={waits.refusedReply}
                    />
                  ))}
                </ul>
              </div>
            )}
          </div>
        </section>
      )}
      {waits.refused.map((entry, index) => (
        <p key={index} role="alert" className="text-sm whitespace-pre-wrap text-overdue-ink">
          The item was closed before your reply to “{entry.text}” was sent.
          {entry.comment && `\nYour comment: ${entry.comment}`}
        </p>
      ))}
      {!waits.closed &&
        waits.elsewhere.map((text, index) => (
          <p key={index} role="alert" className="text-sm text-overdue-ink">
            Someone else replied to “{text}” meanwhile.
          </p>
        ))}
      {!waits.closed && waits.stuckChanged && (
        <p role="alert" className="text-sm text-overdue-ink">
          Someone else changed this meanwhile.
        </p>
      )}
    </>
  );
}

/**
 * The Questions section (ux.md, The item): while questions are open, a link up to them in {@link WaitsForYou}, then
 * what {@link AnsweredQuestions} folds, then {@link AskQuestion}. Shown when the item has any question, or the server
 * offers `ask_question`, or the Ask form is open. A replied row leaves Waits for you and joins the fold.
 */
export function ItemQuestions({ heapRef, item, waits }: { heapRef: HeapRef; item: Item; waits: ItemWaits }) {
  const ask = useAskQuestion(heapRef, item.key);
  const canAsk = item.allowed_actions.includes("ask_question");
  // Kept here, not in the form: an open form keeps the section, so a refetch that takes `ask_question` away (the
  // item was closed meanwhile) doesn't take the typed draft with it.
  const [asking, setAsking] = useState(false);
  const first = waits.open[0];
  if ((item.questions ?? []).length === 0 && !canAsk && !asking) return null;
  return (
    <section aria-label="Questions" className="flex flex-col gap-2 border-t border-line pt-3">
      <h3 className={sectionHeadingClass}>Questions</h3>
      {first && (
        <Button
          onPress={() => {
            const list = document.getElementById(waits.listId);
            list?.querySelector(`[data-question="${first.number}"]`)?.scrollIntoView({ block: "nearest" });
            // Rows without controls (an archived heap) give the focus to the open questions themselves.
            (firstControl(list, first.number) ?? list?.closest<HTMLElement>("[data-open-questions]"))?.focus({
              preventScroll: true,
            });
          }}
          className={`${detailsButtonClass} text-accent-ink`}
        >
          {waits.open.length} open, at the top ↑
        </Button>
      )}
      <AnsweredQuestions heapRef={heapRef} item={item} />
      <AskQuestion item={item} canAsk={canAsk} ask={ask} open={asking} onOpenChange={setAsking} />
    </section>
  );
}

/**
 * One open question with its reply controls, in the item's Waits for you and on the Waiting for me page. `line` is the
 * row's own first line, and `context` what the page folds under the details. The reply and its failures are the
 * same in both: the caller says what to do once the row has been replied to, or turns out to be answered already or
 * on a closed item.
 */
export function QuestionRow({
  heapRef,
  item,
  line,
  question,
  context,
  summary,
  title,
  openTo,
  onReplied,
  onElsewhere,
  onRefused,
}: {
  heapRef: HeapRef;
  item: { id: string; key: string };
  line: ReactNode;
  question: Question;
  context?: ReactNode;
  /** A done proposal's summary line, from the item. */
  summary?: string | null;
  /** The item's title, for the toast that says Close as done closed it. */
  title: string;
  /** Opens the closed item from that toast; none where the item is open already. */
  openTo?: () => void;
  onReplied: (question: Question) => void;
  onElsewhere: (question: Question) => void;
  onRefused: (question: Question, comment: string | null) => void;
}) {
  const reply = useReplyToQuestion(heapRef, item.key);
  const canReply = question.allowed_actions.includes("reply");
  const setToast = useToast();

  const send = (body: QuestionReplyRequest) =>
    reply.mutateAsync({ question, reply: body }).then(
      (saved) => {
        onReplied(question);
        // Close as done is the one reply with a toast: it ends the item.
        if (question.kind === "done_proposal" && body.picked?.[0] === 0 && isClosed(saved.state)) {
          setToast({ message: `“${title}” is done.`, action: openTo && { label: "Open", run: openTo } });
        }
      },
      (error: Error) => {
        if (isAnsweredMeanwhile(error)) onElsewhere(question);
        else if (isClosedMeanwhile(error)) onRefused(question, body.comment ?? null);
      },
    );

  return (
    <li data-item={item.id} data-question={question.number} className="flex flex-col gap-1.5 py-3 first:pt-0 last:pb-0">
      <QuestionHead
        heapRef={heapRef}
        itemId={item.id}
        itemKey={item.key}
        line={line}
        question={question}
        context={context}
        summary={summary}
      />
      {question.kind === "document_review" && question.document && (
        <Link
          to="/teams/$team/heaps/$heap/items/$item/$document"
          params={{ ...heapRef, item: item.key, document: documentSegment(question.document.number) }}
          search={question.document.version ? { v: question.document.version } : {}}
          aria-describedby={textId(item.id, question)}
          className={`${compactButtonClass.primary} ${focusClass} self-start max-sm:w-full`}
        >
          Open document
        </Link>
      )}
      {canReply && question.kind !== "document_review" && (
        <ReplyControls
          describedBy={textId(item.id, question)}
          question={question}
          pending={reply.isPending ? reply.variables.reply : null}
          onSend={send}
        />
      )}
      {reply.error && !isAnsweredMeanwhile(reply.error) && !isClosedMeanwhile(reply.error) && (
        <>
          <p role="alert" className="text-sm text-overdue-ink">
            {itemProblem(reply.error)}
          </p>
          <RequestId error={reply.error} />
        </>
      )}
    </li>
  );
}

/** The controls for one open question: its drafts (picks and comment) live here, so a refetch leaves them alone. */
function ReplyControls({
  describedBy,
  question,
  pending,
  initial,
  onSend,
}: {
  describedBy: string;
  question: Question;
  /** The reply that is being sent, which its button shows saving. */
  pending: QuestionReplyRequest | null;
  /** The reply being changed, which fills the controls; none for an open question. */
  initial?: Question["reply"];
  onSend: (reply: QuestionReplyRequest) => void;
}) {
  const [comment, setComment] = useState(initial?.comment ?? "");
  const [picked, setPicked] = useState<string[]>((initial?.picked ?? []).map(String));
  const trimmed = comment.trim();
  const note = trimmed === "" ? null : comment;

  const commentField = (label: string) => (
    <TextField value={comment} onChange={setComment} aria-describedby={describedBy} className="flex flex-col gap-1">
      <Label className={labelClass}>{label}</Label>
      <TextArea rows={2} className={fieldClass} />
    </TextField>
  );

  if (question.kind === "request" || question.kind === "review" || question.kind === "done_proposal") {
    return (
      <div className="flex flex-col gap-2">
        {commentField(
          question.kind === "done_proposal" ? "Comment, optional: what is left, if not yet" : "Comment, optional",
        )}
        <div className="flex gap-2 max-sm:grid max-sm:grid-cols-2">
          {question.choices.map((label, index) => (
            <Button
              key={label}
              aria-describedby={describedBy}
              isPending={pending !== null}
              onPress={() => onSend({ picked: [index], comment: note })}
              className={`${index === 0 ? compactButtonClass.primary : compactButtonClass.bordered} ${focusClass}`}
            >
              <Saving pending={pending?.picked?.[0] === index} />
              {label}
            </Button>
          ))}
        </div>
      </div>
    );
  }

  if (question.choices.length === 0) {
    return (
      <div className="flex flex-col gap-2">
        <TextField
          value={comment}
          onChange={setComment}
          isRequired
          aria-describedby={describedBy}
          className="flex flex-col gap-1"
        >
          <Label className={labelClass}>Answer</Label>
          <TextArea rows={2} className={fieldClass} />
        </TextField>
        <Button
          aria-describedby={describedBy}
          isPending={pending !== null}
          isDisabled={trimmed === ""}
          onPress={() => onSend({ picked: [], comment })}
          className={`${compactButtonClass.primary} ${focusClass} self-start max-sm:w-full`}
        >
          <Saving pending={pending !== null} />
          Reply
        </Button>
      </div>
    );
  }

  const choices = question.choices.map((label, index) => ({ value: String(index), label }));
  const group = question.many ? (
    <CheckboxGroup aria-label={question.text} value={picked} onChange={setPicked} className="flex flex-col">
      {choices.map((choice) => (
        <Checkbox key={choice.value} value={choice.value} className={pickClass}>
          {({ isSelected }) => (
            <>
              <span aria-hidden="true" className={`${pickBoxClass} rounded-md`}>
                {isSelected && <span className="size-2 rounded-sm bg-surface" />}
              </span>
              <span className="min-w-0 break-words">
                <LinkedText text={choice.label} />
              </span>
            </>
          )}
        </Checkbox>
      ))}
    </CheckboxGroup>
  ) : (
    <RadioGroup
      aria-label={question.text}
      value={picked[0] ?? null}
      onChange={(value) => setPicked([value])}
      className="flex flex-col"
    >
      {choices.map((choice) => (
        <Radio key={choice.value} value={choice.value} className={pickClass}>
          {({ isSelected }) => (
            <>
              <span aria-hidden="true" className={`${pickBoxClass} rounded-full`}>
                {isSelected && <span className="size-2 rounded-full bg-surface" />}
              </span>
              <span className="min-w-0 break-words">
                <LinkedText text={choice.label} />
              </span>
            </>
          )}
        </Radio>
      ))}
    </RadioGroup>
  );

  return (
    <div className="flex flex-col gap-2">
      {group}
      {commentField("Comment, optional")}
      <Button
        aria-describedby={describedBy}
        isPending={pending !== null}
        isDisabled={picked.length === 0}
        onPress={() => onSend({ picked: picked.map(Number).sort((a, b) => a - b), comment: note })}
        className={`${compactButtonClass.primary} ${focusClass} self-start max-sm:w-full`}
      >
        <Saving pending={pending !== null} />
        Reply
      </Button>
    </div>
  );
}

/**
 * The questions that don't wait, folded under the open ones: the answered ones and the ones closing the item withdrew.
 * The summary counts the answered, and the withdrawn when there are no answered, as "2 answered" or "1 closed". An
 * answered question the server offers `reply` on has Change reply.
 */
function AnsweredQuestions({ heapRef, item }: { heapRef: HeapRef; item: Item }) {
  const [message, setMessage] = useState("");
  const listed = (item.questions ?? []).filter(
    (question) => question.state === "answered" || question.state === "withdrawn",
  );
  if (listed.length === 0) return null;
  const answered = listed.filter((question) => question.state === "answered").length;
  const closed = listed.length - answered;
  const summary = answered > 0 ? `${answered} answered${closed > 0 ? `, ${closed} closed` : ""}` : `${closed} closed`;
  return (
    <>
      <span role="status" className="sr-only">
        {message}
      </span>
      <details className="group">
        <summary className="inline-flex min-h-9 cursor-pointer list-none items-center gap-1 text-[13px] font-medium text-ink-soft select-none hover:text-ink pointer-coarse:min-h-11 [&::-webkit-details-marker]:hidden">
          <ChevronRight
            aria-hidden="true"
            className="size-3.5 transition-transform group-open:rotate-90 motion-reduce:transition-none"
          />
          {summary}
        </summary>
        <ul className="mt-1 flex flex-col divide-y divide-line pl-3">
          {listed.map((question) => (
            <AnsweredRow
              key={question.number}
              heapRef={heapRef}
              item={item}
              question={question}
              onChanged={() => setMessage(`Changed the reply to “${question.text}”.`)}
            />
          ))}
        </ul>
      </details>
    </>
  );
}

/** One listed question, with its Change reply when it is answered and the server offers `reply`. */
function AnsweredRow({
  heapRef,
  item,
  question,
  onChanged,
}: {
  heapRef: HeapRef;
  item: Item;
  question: Question;
  onChanged: () => void;
}) {
  // The version the form opened on, sent with the change: a refetch while it is open doesn't move it.
  const [changing, setChanging] = useState<number | null>(null);
  const reply = useReplyToQuestion(heapRef, item.key);
  const focusAfterRender = useFocusAfterRender();
  const row = useRef<HTMLLIElement>(null);
  // A document review is answered on its document's page only.
  const canChange =
    question.state === "answered" && question.kind !== "document_review" && question.allowed_actions.includes("reply");

  const open = () => {
    reply.reset();
    setChanging(question.version);
    focusAfterRender(() =>
      row.current?.querySelector<HTMLElement>("[data-changing] :is(input, textarea, button):not(:disabled)"),
    );
  };
  const close = () => {
    setChanging(null);
    // A change that closed the item (Not yet to Close as done) takes Change reply away: focus stays on the row.
    focusAfterRender(() => row.current?.querySelector<HTMLElement>("[data-change-reply]") ?? row.current);
  };
  const send = (body: QuestionReplyRequest) =>
    reply.mutateAsync({ question, reply: body, version: changing ?? question.version }).then(
      () => {
        onChanged();
        close();
      },
      () => {},
    );

  return (
    <li ref={row} tabIndex={-1} className="flex flex-col gap-1 py-3 outline-none first:pt-1 last:pb-1">
      <QuestionHead
        heapRef={heapRef}
        itemId={item.id}
        itemKey={item.key}
        line={<p className="text-xs text-muted">{kindLine(item, question)}</p>}
        question={question}
      />
      <Outcome question={question} />
      {canChange && changing === null && (
        <Button
          data-change-reply=""
          onPress={open}
          className={`${compactButtonClass.bordered} ${focusClass} self-start max-sm:w-full`}
        >
          Change reply
        </Button>
      )}
      {canChange && changing !== null && (
        <div data-changing="" className="flex flex-col gap-2">
          <ReplyControls
            describedBy={textId(item.id, question)}
            question={question}
            pending={reply.isPending ? reply.variables.reply : null}
            initial={question.reply}
            onSend={send}
          />
          <Button
            onPress={close}
            isDisabled={reply.isPending}
            className={`${compactButtonClass.bordered} ${focusClass} self-start max-sm:w-full`}
          >
            Cancel
          </Button>
          {reply.error && (
            <>
              <p role="alert" className="text-sm text-overdue-ink">
                {itemProblem(reply.error)}
              </p>
              <RequestId error={reply.error} />
            </>
          )}
        </div>
      )}
    </li>
  );
}

/** What became of a listed question: the reply and who made it, or that closing the item withdrew it. */
function Outcome({ question }: { question: Question }) {
  const by = useUserNameAtStart(question.reply?.replied_by);
  const reply = question.reply;
  if (question.state === "withdrawn") return <p className="text-sm text-muted">Withdrawn</p>;
  if (!reply) return null;
  const labels = reply.picked.map((index) => question.choices[index] ?? "");
  const who = by ? `${by}, ` : "";
  return (
    <>
      {labels.length > 0 && (
        <p className="text-sm break-words">
          →{" "}
          {labels.map((label, index) => (
            <Fragment key={index}>
              {index > 0 && ", "}
              <LinkedText text={label} />
            </Fragment>
          ))}
        </p>
      )}
      {reply.comment && <Markdown text={reply.comment} />}
      <p className="text-xs text-muted">
        {who}
        {reply.replied_label}
      </p>
    </>
  );
}
