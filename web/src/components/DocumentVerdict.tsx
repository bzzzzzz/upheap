import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { Button, Label, TextArea, TextField } from "react-aria-components";

import type { HeapRef } from "../api/client";
import type { DocumentComment, Item, Question } from "../api/schema";
import { useItem } from "../api/queries/items";
import { useReplyToQuestion } from "../api/queries/questions";
import { useMe } from "../api/queries/me";
import { compactButtonClass } from "./buttons";
import { itemProblem } from "./itemProblems";
import { fieldClass, focusClass, isAnsweredMeanwhile, isClosedMeanwhile, labelClass } from "./ItemQuestions";
import { RequestId } from "./RequestId";
import { Saving } from "./Saving";
import { sectionHeadingClass } from "./sectionHeading";

/** The open document review of document `number`, when the person may reply to it. */
function reviewOf(item: Item | undefined, number: number): Question | undefined {
  return item?.questions?.find(
    (question) =>
      question.kind === "document_review" &&
      question.state === "open" &&
      question.document?.number === number &&
      question.allowed_actions.includes("reply"),
  );
}

/**
 * The newest version of document `number` that `person` gave a verdict on, from the item's answered document reviews;
 * `undefined` when they gave none.
 */
function lastReviewedBy(item: Item | undefined, number: number, person: string | undefined): number | undefined {
  const versions = (item?.questions ?? []).flatMap((question) =>
    question.kind === "document_review" &&
    question.state === "answered" &&
    question.document?.number === number &&
    question.document.version != null &&
    person !== undefined &&
    question.reply?.replied_by?.id === person
      ? [question.document.version]
      : [],
  );
  return versions.length === 0 ? undefined : Math.max(...versions);
}

/**
 * The verdict on a document an agent asked for review of (ux.md, Documents): Approve, or Request changes with a note or
 * with comments made on the document since the review was asked. Shown while the item has such an open review the
 * person may reply to. On a wide screen it is a block at the top of the comments rail; on a narrow one, a bar stuck to the
 * foot of the screen, the last thing on the page. The status line outlives the panel, which goes once the question is
 * answered.
 */
export function DocumentVerdict({
  heap,
  item,
  number,
  shown,
  from,
  comments,
  wide,
}: {
  heap: HeapRef;
  item: string;
  number: number;
  shown: number;
  /** The older version Show changes compares with, when it is on. */
  from: number | undefined;
  comments: DocumentComment[] | undefined;
  wide: boolean;
}) {
  const itemRead = useItem(heap, item);
  const { data: me } = useMe();
  const reply = useReplyToQuestion(heap, item);
  const [note, setNote] = useState("");
  const [noteOpen, setNoteOpen] = useState(false);
  const [message, setMessage] = useState("");
  const [elsewhere, setElsewhere] = useState(false);
  const [refused, setRefused] = useState(false);
  const question = reviewOf(itemRead.data, number);

  const status = (
    <span role="status" className="sr-only">
      {message}
    </span>
  );
  const problems = (
    <>
      {elsewhere && (
        <p role="alert" className="text-sm text-overdue-ink">
          Someone else replied to this review meanwhile.
        </p>
      )}
      {refused && (
        <p role="alert" className="text-sm text-overdue-ink">
          The item was closed before your reply was sent.
        </p>
      )}
      {reply.error && !isAnsweredMeanwhile(reply.error) && !isClosedMeanwhile(reply.error) && (
        <>
          <p role="alert" className="text-sm text-overdue-ink">
            {itemProblem(reply.error)}
          </p>
          <RequestId error={reply.error} />
        </>
      )}
    </>
  );
  if (!question) {
    return (
      <>
        {status}
        {problems}
      </>
    );
  }

  const trimmed = note.trim();
  const commented = comments?.some(
    (comment) => me !== undefined && comment.created_by?.id === me.user.id && comment.created_at >= question.asked_at,
  );
  const canRequest = trimmed !== "" || commented === true;
  const asker = question.asked_by?.display_name ?? "Someone";
  const reviewed = question.document?.version ?? shown;
  const last = lastReviewedBy(itemRead.data, number, me?.user.id);
  const since = last !== undefined && last < shown && from !== last ? last : undefined;
  const pending = reply.isPending ? reply.variables.reply.picked?.[0] : undefined;
  const send = (pick: number) => {
    setElsewhere(false);
    setRefused(false);
    void reply.mutateAsync({ question, reply: { picked: [pick], comment: trimmed === "" ? null : note } }).then(
      () => {
        setMessage(pick === 0 ? "Approved" : "Changes requested");
        setNote("");
        setNoteOpen(false);
      },
      (error: Error) => {
        if (isAnsweredMeanwhile(error)) setElsewhere(true);
        else if (isClosedMeanwhile(error)) setRefused(true);
      },
    );
  };

  const line = (
    <>
      <p className="text-xs text-muted">
        Review asked by {asker}&apos;s agent · round {question.review?.round ?? 1}
      </p>
      <p className="text-base leading-snug font-semibold break-words">{question.text}</p>
      {reviewed !== shown && (
        <p className="text-sm">
          This review is on v{reviewed}.{" "}
          <Link
            to="/teams/$team/heaps/$heap/items/$item/$document"
            params={{ ...heap, item, document: `d${number}` }}
            search={{ v: reviewed }}
            className="text-accent-ink underline underline-offset-2"
          >
            Open v{reviewed}
          </Link>
        </p>
      )}
      {since !== undefined && (
        <p className="text-sm">
          <Link
            to="/teams/$team/heaps/$heap/items/$item/$document"
            params={{ ...heap, item, document: `d${number}` }}
            search={{ v: shown, from: since }}
            className="text-accent-ink underline underline-offset-2"
          >
            Changes since v{since}, the version you last reviewed <span aria-hidden="true">→</span>
          </Link>
        </p>
      )}
    </>
  );
  const noteField = (
    <TextField value={note} onChange={setNote} className="flex flex-col gap-1">
      <Label className={labelClass}>Note</Label>
      <TextArea rows={2} className={fieldClass} />
    </TextField>
  );
  const hint = !canRequest && (
    <p id="verdict-hint" className="text-xs text-muted">
      Add a comment or a note first.
    </p>
  );
  const buttons = (
    <div className="flex gap-2 max-sm:grid max-sm:grid-cols-2">
      <Button
        isPending={reply.isPending}
        onPress={() => send(0)}
        className={`${compactButtonClass.primary} ${focusClass}`}
      >
        <Saving pending={pending === 0} />
        Approve
      </Button>
      <Button
        isPending={reply.isPending}
        isDisabled={!canRequest}
        aria-describedby={canRequest ? undefined : "verdict-hint"}
        onPress={() => send(1)}
        className={`${compactButtonClass.bordered} ${focusClass}`}
      >
        <Saving pending={pending === 1} />
        Request changes
      </Button>
    </div>
  );

  if (wide) {
    return (
      <section
        aria-label="Review"
        className="mb-4 flex flex-col gap-2 rounded-xl border-2 border-accent bg-accent/10 p-3"
      >
        {status}
        <h2 className={sectionHeadingClass}>Review</h2>
        {line}
        {noteField}
        {buttons}
        {hint}
        {problems}
      </section>
    );
  }
  return (
    <section
      aria-label="Review"
      className="sticky bottom-0 z-20 max-sm:bottom-(--phone-tabs-height) flex flex-col gap-2 border-t border-line bg-surface p-3 shadow-lg"
    >
      {status}
      {line}
      {noteOpen && noteField}
      <div className="flex flex-col gap-2">
        {buttons}
        <Button
          aria-expanded={noteOpen}
          onPress={() => setNoteOpen((open) => !open)}
          className={`${compactButtonClass.quiet} ${focusClass} self-start`}
        >
          Note
        </Button>
        {hint}
      </div>
      {problems}
    </section>
  );
}
