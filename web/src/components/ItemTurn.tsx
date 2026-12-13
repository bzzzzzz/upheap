import { Link } from "@tanstack/react-router";
import { Bot } from "lucide-react";
import { useId, useRef, useState, type FormEvent, type ReactNode, type RefObject } from "react";
import { Button, Label, Radio, RadioGroup, TextArea, TextField } from "react-aria-components";

import { ApiProblem, requestIdOf, type HeapRef } from "../api/client";
import type { Goal, Item, Reach, Turn, UserRef } from "../api/schema";
import { useMe } from "../api/queries/me";
import { useRedoTurn, useSendToAgent, useTakeBack } from "../api/queries/turns";
import { TAKE_BACK_QUESTION } from "./agentConfirm";
import { chipClass, compactButtonClass } from "./buttons";
import { InlineConfirm } from "./InlineConfirm";
import { itemProblem } from "./itemProblems";
import { GOAL_LABELS, STAGE_LABELS } from "./labels";
import { PHONE, useMedia } from "./media";
import { useOverListLink } from "./overList";
import { PopoverSheet } from "./PopoverSheet";
import { Saving } from "./Saving";
import { Sheet } from "./Sheet";
import { heapNameOf } from "./teamName";
import { useToast } from "./UndoToast";
import { useConfirmation } from "./useConfirmation";
import { useFocusAfterRender } from "./useFocusAfterRender";
import { RequestId } from "./RequestId";

export const focusClass = "outline-none data-[focus-visible]:outline-2 data-[focus-visible]:outline-accent";
const pickClass = `group flex min-h-9 items-center gap-2 text-sm ${focusClass} pointer-coarse:min-h-11`;
const pickBoxClass =
  "flex size-5 shrink-0 items-center justify-center rounded-full border border-line-strong bg-surface group-data-[focus-visible]:outline-2 group-data-[focus-visible]:outline-accent group-data-[selected]:border-ink group-data-[selected]:bg-ink";
export const labelClass = "text-xs font-medium text-ink-soft";
export const fieldClass =
  "field-sizing-content min-h-20 w-full rounded-lg border border-line bg-surface px-2 py-1.5 text-base outline-none focus:border-accent";

/**
 * Who holds the item when it is someone else's agent, else `null` (ux.md, The list §14, The item §15): the item has a
 * turn, its holder isn't the viewer. While the viewer isn't known yet it is `null`, so everything reads as for one's own.
 */
export function useHeldBy(item: Item): UserRef | null {
  const { data: me } = useMe();
  return item.turn && item.holder && me && item.holder.id !== me.user.id ? item.holder : null;
}

/**
 * What the agent chip reads (ux.md, The item §15): where the turn is going, that it waits for the person, or that it is
 * stuck, or that it waits until the item is unblocked. A turn sent all the way names its reach: its goal is only the first stop, so "to with context" would mislead.
 * Someone else's agent is named instead of "Agent".
 */
const chipText = (item: Item, turn: Turn, heldBy: UserRef | null) => {
  const agent = heldBy ? `${heldBy.display_name}'s agent` : "Agent";
  return turn.stuck
    ? heldBy
      ? `${agent} · stuck`
      : "Agent stuck"
    : item.waits_for_you
      ? "Agent · waiting for you"
      : item.agent_state === "blocked"
        ? `${agent} · waits until unblocked`
        : turn.reach === "all_the_way"
          ? `${agent} · all the way`
          : `${agent} · to ${GOAL_LABELS[turn.goal]}`;
};

/**
 * Who has the item, when an agent does (ux.md, The item §15): a chip in the status line that opens a popover on a wide
 * screen and a tablet, a sheet on a phone, with since when, where it is going, the person's line and how it began,
 * and Take back, which asks first, inline in the popover or in a sheet on a phone. While the turn is stuck the popover
 * only says so: Retry and Take back are in Waits for you. `onTakenBack` runs once the turn is taken back, which
 * removes the chip, so the caller that stays moves focus on.
 */
export function AgentChip({ heapRef, item, onTakenBack }: { heapRef: HeapRef; item: Item; onTakenBack: () => void }) {
  const takeBack = useTakeBack(heapRef);
  const phone = useMedia(PHONE);
  const questionId = useId();
  const chip = useRef<HTMLButtonElement>(null);
  const focusAfterRender = useFocusAfterRender();
  const [open, setOpen] = useState(false);
  const { confirming, ask, cancel, dismiss, buttonRef: takeBackButton } = useConfirmation();
  const heldBy = useHeldBy(item);
  const turn = item.turn;
  if (!turn) return null;

  // On someone else's agent's item the held banner holds Take back, so the popover doesn't offer it twice.
  const canTakeBack = item.allowed_actions.includes("take_back") && !turn.stuck && !heldBy;
  const confirmingTakeBack = canTakeBack && confirming;
  const close = () => {
    dismiss();
    setOpen(false);
    focusAfterRender(() => chip.current);
  };
  const takeBackNow = () =>
    takeBack.mutateAsync(item).then(
      () => {
        dismiss();
        setOpen(false);
        onTakenBack();
      },
      () => undefined,
    );

  return (
    <>
      <button
        ref={chip}
        type="button"
        data-agent-chip=""
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`Who has it: ${chipText(item, turn, heldBy)}`}
        onClick={() => {
          takeBack.reset();
          setOpen(true);
        }}
        className={`${chipClass} ${turn.stuck ? "border-accent bg-accent/10 font-medium text-accent-ink" : ""}`}
      >
        {chipText(item, turn, heldBy)}
      </button>
      {/* On a phone the question is a sheet of its own in place of the sheet that asked it. */}
      <PopoverSheet
        title="Who has it"
        triggerRef={chip}
        isOpen={open && !(phone && confirmingTakeBack)}
        onClose={close}
        placement="bottom start"
        size="narrow"
      >
        <TurnText item={item} turn={turn} agent={heldBy ? `${heldBy.display_name}'s agent` : "an agent"} />
        {canTakeBack &&
          (confirmingTakeBack && !phone ? (
            <InlineConfirm
              question={TAKE_BACK_QUESTION}
              confirmLabel="Take back"
              pending={takeBack.isPending}
              error={takeBack.error}
              onConfirm={() => void takeBackNow()}
              onCancel={cancel}
            />
          ) : (
            <Button
              ref={takeBackButton}
              onPress={() => {
                takeBack.reset();
                ask();
              }}
              className={`${compactButtonClass.bordered} self-start ${focusClass}`}
            >
              Take back
            </Button>
          ))}
      </PopoverSheet>
      {phone && (
        <Sheet
          title="Take back"
          role="alertdialog"
          describedBy={questionId}
          isOpen={open && confirmingTakeBack}
          onClose={cancel}
          aside={item.title}
        >
          <div className="flex flex-col gap-2 pb-1">
            <p id={questionId} className="px-1 py-1 text-[15px] text-ink">
              {TAKE_BACK_QUESTION}
            </p>
            <button
              type="button"
              autoFocus
              disabled={takeBack.isPending}
              aria-busy={takeBack.isPending || undefined}
              onClick={() => void takeBackNow()}
              className="flex min-h-13 items-center justify-center gap-2 rounded-xl bg-overdue-ink text-[15px] font-semibold text-surface disabled:not-aria-busy:opacity-40"
            >
              <Saving pending={takeBack.isPending} />
              Take back
            </button>
            <button
              type="button"
              disabled={takeBack.isPending}
              onClick={cancel}
              className="min-h-13 rounded-xl border border-line text-[15px] text-ink disabled:opacity-40"
            >
              Cancel
            </button>
            {takeBack.error && (
              <>
                <p role="alert" className="text-sm text-overdue-ink">
                  {itemProblem(takeBack.error)}
                </p>
                <RequestId error={takeBack.error} />
              </>
            )}
          </div>
        </Sheet>
      )}
    </>
  );
}

const heldBannerClass = "flex flex-col gap-2.5 rounded-lg border border-agent/30 bg-agent-soft/50 px-3 py-2.5";

/**
 * Says who holds the item (ux.md, The item §15), with Take back for whoever may: always when it is someone else's
 * agent, who and since when; and when it is the viewer's own agent but no run has taken it yet, that it is queued and
 * since when, so an item waiting for a loop that isn't running doesn't look like work in progress. Take back asks
 * first, inline, at every width. An item split from a note someone else's agent has, with no turn of its own, is
 * held with the note: the banner names the note, linked, and has no Take back, which is done on the note.
 * `onTakenBack` runs once the turn is taken back, which removes the banner, so the caller that stays moves focus on.
 */
export function HeldBanner({ heapRef, item, onTakenBack }: { heapRef: HeapRef; item: Item; onTakenBack: () => void }) {
  const takeBack = useTakeBack(heapRef);
  const { confirming, ask, cancel, buttonRef } = useConfirmation();
  const { data: me } = useMe();
  const heldBy = useHeldBy(item);
  const turn = item.turn;
  if (!turn) return item.held_with_note ? <HeldWithNoteBanner item={item} held={item.held_with_note} /> : null;
  const noRunYet = item.agent_state === "queued" && turn.runs === 0;
  const mine = !heldBy && noRunYet && item.holder != null && item.holder.id === me?.user.id;
  if (!heldBy && !mine) return null;
  const name = heldBy?.display_name;
  const canTakeBack = item.allowed_actions.includes("take_back");
  return (
    <section aria-label="Who holds it" className={heldBannerClass}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <div className="flex min-w-0 flex-1 basis-60 items-start gap-2">
          <Bot aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-agent" />
          <p className="text-sm break-words">
            {name === undefined ? (
              <>
                <b className="font-semibold">With your agent, queued since {turn.opened_label}.</b> No run has taken it
                yet: start one in a terminal with <code className="font-mono text-[13px]">upheap work run</code>.
              </>
            ) : (
              <>
                <b className="font-semibold">
                  {noRunYet
                    ? `Waits for ${name}'s agent since ${turn.opened_label}. No run has taken it yet.`
                    : `${name}'s agent has this item since ${turn.opened_label}.`}
                </b>{" "}
                Only {name} can change it until the turn ends.
              </>
            )}
          </p>
        </div>
        {canTakeBack && !confirming && (
          <Button
            ref={buttonRef}
            onPress={() => {
              takeBack.reset();
              ask();
            }}
            className={`${compactButtonClass.bordered} ${focusClass}`}
          >
            Take back
          </Button>
        )}
      </div>
      {canTakeBack && confirming && (
        <div className="border-t border-agent/30 pt-2.5">
          <InlineConfirm
            question={
              name === undefined
                ? TAKE_BACK_QUESTION
                : `Take it back from ${name}'s agent? Its run stops and the questions it asked are withdrawn.`
            }
            confirmLabel="Take back"
            pending={takeBack.isPending}
            error={takeBack.error}
            onConfirm={() => void takeBack.mutateAsync(item).then(onTakenBack, () => undefined)}
            onCancel={cancel}
          />
        </div>
      )}
    </section>
  );
}

/**
 * Sends an item to an agent and says so (ux.md, The item §15): a toast naming where the turn is going, with Undo, which
 * takes the turn back (recorded in the item's history, with no second toast), or an error toast. The one place that
 * builds that toast, for the item's form and the list row's quick send. `sendWithUndo` resolves with the item the
 * server answered, or `undefined` when the send failed. The form says a failure in itself instead (`toastErrors` off),
 * from the returned `error`. The send carries the item's `changed_at`, so one made after someone else changed the item is
 * refused; a list row's item has none, and its send goes on.
 */
export function useSendWithUndo(heapRef: HeapRef, toastErrors = true) {
  const send = useSendToAgent();
  const takeBack = useTakeBack(heapRef);
  const setToast = useToast();
  const { data: me } = useMe();
  const sendWithUndo = (
    item: Item,
    reach: Reach,
    line: string | null,
    goal?: Goal,
    acceptHeap?: boolean,
  ): Promise<Item | undefined> =>
    send
      .mutateAsync({
        heap: heapRef,
        item,
        body: {
          reach,
          line,
          changed_at: item.changed_at,
          ...(goal && { goal }),
          ...(acceptHeap && { accept_heap: true }),
        },
      })
      .then(
        (saved) => {
          setToast({
            message: saved.turn ? `Sent to an agent, going to: ${GOAL_LABELS[saved.turn.goal]}.` : "Sent to an agent.",
            undo: () =>
              void takeBack
                .mutateAsync(saved)
                .then(undefined, (error: Error) =>
                  setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) }),
                ),
          });
          return saved;
        },
        (error: Error) => {
          if (!toastErrors) return undefined;
          if (error instanceof ApiProblem && error.code === "heap_not_agents") {
            const heapName = heapNameOf(me, heapRef);
            setToast({
              message: `Your agent doesn't take work from ${heapName}.`,
              action: {
                label: `Add ${heapName} and send`,
                run: () => void sendWithUndo(item, reach, line, goal, true),
              },
            });
          } else setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });
          return undefined;
        },
      );
  return { sendWithUndo, pending: send.isPending, error: send.error };
}

/**
 * The button in the item's status line before an agent has the item (ux.md, The item §15), which opens the form that
 * sends it: how far, and a line for the agent. A popover under the button on a wide screen and a tablet, a sheet on a
 * phone. The server decides when sending is allowed (`send_to_agent`) and when there is a goal to offer (`next_goal`,
 * and `goal_choices` for a note as written, which may also go straight to defined); the button shows only then.
 * `onSent` runs once a send has closed the form, for the caller that moves focus on to the agent chip, which replaces
 * this button. Cancelling returns focus to the button.
 */
export function SendToAgentButton({ heapRef, item, onSent }: { heapRef: HeapRef; item: Item; onSent: () => void }) {
  const button = useRef<HTMLButtonElement>(null);
  const focusAfterRender = useFocusAfterRender();
  const [open, setOpen] = useState(false);
  const goal = item.allowed_actions.includes("send_to_agent") ? item.next_goal : null;
  if (item.turn || !goal) return null;
  return (
    <>
      <button
        ref={button}
        type="button"
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
        className={`${chipClass} gap-1`}
      >
        <Bot aria-hidden="true" className="size-3.5" />
        Send to an agent
      </button>
      <SendToAgent
        heapRef={heapRef}
        item={item}
        goal={goal}
        goalChoices={item.goal_choices}
        isOpen={open}
        onClose={(sent) => {
          setOpen(false);
          if (sent) onSent();
          else focusAfterRender(() => button.current);
        }}
        triggerRef={button}
      />
    </>
  );
}

/**
 * The form that sends the item to an agent (ux.md, The item §15). Send acts at once, closes the form and shows the
 * toast with Undo.
 */
function SendToAgent({
  heapRef,
  item,
  goal,
  goalChoices,
  isOpen,
  onClose,
  triggerRef,
}: {
  heapRef: HeapRef;
  item: Item;
  goal: Goal;
  goalChoices: Goal[];
  isOpen: boolean;
  /** Closes the form; `sent` is whether a send closed it. */
  onClose: (sent: boolean) => void;
  triggerRef: RefObject<HTMLElement | null>;
}) {
  const { sendWithUndo, pending, error } = useSendWithUndo(heapRef, false);
  // Someone else's send that arrives while the form is open closes it: the chip shows the agent has the item.
  const formOpen = isOpen && !item.turn;
  // Set by a send made here. Focus moving to the chip closes the popover as if it was left, which mustn't cancel it.
  const sent = useRef(false);
  // The form's draft lives here, not in the form the popover unmounts, so closing it keeps the draft (ux.md, Rules
  // §1). Send and Cancel clear it.
  const [draft, setDraft] = useState<SendDraft>(emptySendDraft);
  const { data: me } = useMe();
  // The send was refused because the heap isn't one of the agent's: the form offers to add it. It stays offered while
  // the send that adds it is on its way, when the mutation has no error to show.
  const refused = error instanceof ApiProblem && error.code === "heap_not_agents";
  const [adding, setAdding] = useState(false);
  const offered = refused || adding;

  const sendNow = (reach: Reach, line: string, picked?: Goal) => {
    sent.current = false;
    const acceptHeap = offered;
    setAdding(acceptHeap);
    return sendWithUndo(item, reach, line.trim() === "" ? null : line, picked, acceptHeap).then((saved) => {
      setAdding(false);
      if (!saved) return;
      sent.current = true;
      setDraft(emptySendDraft);
      onClose(true);
    });
  };

  return (
    <PopoverSheet
      title="Send to an agent"
      triggerRef={triggerRef}
      isOpen={formOpen}
      onClose={() => {
        if (!sent.current) onClose(false);
      }}
      placement="bottom start"
      size="narrow"
    >
      <SendForm
        goal={goal}
        goalChoices={goalChoices}
        pending={pending}
        draft={draft}
        acceptHeap={offered ? heapNameOf(me, heapRef) : undefined}
        onDraftChange={setDraft}
        onSend={(reach, line, picked) => void sendNow(reach, line, picked)}
        onCancel={() => {
          setDraft(emptySendDraft);
          onClose(false);
        }}
      />
      {error && !refused && (
        <>
          <p role="alert" className="text-sm text-overdue-ink">
            {itemProblem(error)}
          </p>
          <RequestId error={error} />
        </>
      )}
    </PopoverSheet>
  );
}

/**
 * What an agent having the item means: since when, where it is going, the pull request it watches, what the person
 * said and how it began.
 */
function TurnText({ item, turn, agent }: { item: Item; turn: Turn; agent: string }) {
  const goal = GOAL_LABELS[turn.goal];
  const Agent = agent.charAt(0).toUpperCase() + agent.slice(1);
  return (
    <>
      <p className="text-sm">
        {turn.stuck
          ? `${Agent} is stuck, going to: ${goal}.`
          : item.waits_for_you
            ? `An agent is waiting for your answer, going to: ${goal}.`
            : `With ${agent} since ${turn.opened_label}, going to: ${goal}${turn.reach === "all_the_way" ? ", all the way" : ""}`}
      </p>
      {item.agent_state === "watching" && turn.watch && (
        <p className="text-sm">
          Watching{" "}
          <a
            href={turn.watch.url}
            target="_blank"
            rel="noopener noreferrer"
            className="text-accent-ink underline underline-offset-2 outline-none focus-visible:outline-2 focus-visible:outline-accent"
          >
            PR #{turn.watch.number}
          </a>{" "}
          since {turn.watch.since_label}. It comes back on a new comment, a failed check, a merge conflict, a merge or a
          close.
        </p>
      )}
      {turn.line && <p className="text-sm break-words whitespace-pre-wrap text-ink-soft">“{turn.line}”</p>}
      {turn.source === "prepare" && <p className="text-xs text-muted">Prepared on add</p>}
    </>
  );
}

/** One choice of how far, in the form's radio group. */
export function HowFar({ value, children }: { value: string; children: ReactNode }) {
  return (
    <Radio value={value} className={pickClass}>
      {({ isSelected }) => (
        <>
          <span aria-hidden="true" className={pickBoxClass}>
            {isSelected && <span className="size-2 rounded-full bg-surface" />}
          </span>
          {children}
        </>
      )}
    </Radio>
  );
}

/** What the send form holds until it sends or is cancelled: how far, and the line for the agent. */
type SendDraft = { choice: "one" | "further" | "all_the_way"; line: string };
const emptySendDraft: SendDraft = { choice: "one", line: "" };

/**
 * The form that sends the item: how far, and an optional line for the agent. Its draft is held by the caller, so a
 * refetch of the item and closing the form both leave it alone. A defined task has one way to go, to done. A note
 * as written has a third choice, "To defined", between going one state and going all the way: it sends one turn with
 * that goal. `onSend` gets the goal only for that choice.
 */
function SendForm({
  goal,
  goalChoices,
  pending,
  draft,
  acceptHeap,
  onDraftChange,
  onSend,
  onCancel,
}: {
  goal: Goal;
  goalChoices: Goal[];
  pending: boolean;
  draft: SendDraft;
  /** The name of the heap the send was refused in, which the button row then offers to add. */
  acceptHeap?: string | undefined;
  onDraftChange: (draft: SendDraft) => void;
  onSend: (reach: Reach, line: string, goal?: Goal) => void;
  onCancel: () => void;
}) {
  const { choice, line } = draft;
  // The goal past the default one, when the server offers it. If it stops being offered while "To defined" is picked
  // (the item changed meanwhile), the pick counts as "one".
  const further = goalChoices.find((other) => other !== goal);
  const picked = choice === "further" && !further ? "one" : choice;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (goal === "done") onSend("one", line);
    else if (picked === "further" && further) onSend("one", line, further);
    else onSend(picked === "all_the_way" ? "all_the_way" : "one", line);
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      {goal === "done" ? (
        <p className="text-sm">To {GOAL_LABELS.done}</p>
      ) : (
        <RadioGroup
          aria-label="How far"
          value={picked}
          onChange={(value) => onDraftChange({ ...draft, choice: value as SendDraft["choice"] })}
          className="flex flex-col"
        >
          <HowFar value="one">To {GOAL_LABELS[goal]}</HowFar>
          {further && <HowFar value="further">To {GOAL_LABELS[further]}</HowFar>}
          <HowFar value="all_the_way">All the way</HowFar>
        </RadioGroup>
      )}
      <TextField
        value={line}
        onChange={(next) => onDraftChange({ ...draft, line: next })}
        className="flex flex-col gap-1"
      >
        <Label className={labelClass}>A line for the agent (optional)</Label>
        <TextArea rows={3} className={fieldClass} />
      </TextField>
      {acceptHeap !== undefined && (
        <p role="alert" className="text-sm break-words">
          Your agent doesn't take work from {acceptHeap}.
        </p>
      )}
      <div className="flex gap-2 max-sm:grid max-sm:grid-cols-2">
        <Button type="submit" isPending={pending} className={`${compactButtonClass.primary} ${focusClass}`}>
          <Saving pending={pending} />
          {acceptHeap === undefined ? "Send" : `Add ${acceptHeap} and send`}
        </Button>
        <Button onPress={onCancel} className={`${compactButtonClass.quiet} ${focusClass}`}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

/**
 * "Changes asked…" in the item's status line when an agent brought the item to a stable state short of done and the
 * server offers `redo_turn` (ux.md, The item §15): opens a form that says what is wrong and sends the item back, to the
 * same goal. A popover on a wide screen and a tablet, a sheet on a phone. `onSent` runs once the send has closed the
 * form, for the caller that moves focus on to the agent chip, which the new turn brings. Cancelling returns focus to
 * the button. The draft lives here, so closing the popover keeps it for the next open (ux.md, Rules §1); Send back
 * and Cancel clear it.
 */
export function ChangesAskedButton({ heapRef, item, onSent }: { heapRef: HeapRef; item: Item; onSent: () => void }) {
  const button = useRef<HTMLButtonElement>(null);
  const focusAfterRender = useFocusAfterRender();
  const redo = useRedoTurn(heapRef);
  const setToast = useToast();
  const [open, setOpen] = useState(false);
  const [line, setLine] = useState("");
  // Set by a send made here. Focus moving to the chip closes the popover as if it was left, which mustn't cancel it.
  const sent = useRef(false);
  if (item.turn || !item.allowed_actions.includes("redo_turn")) return null;

  const close = () => {
    setOpen(false);
    focusAfterRender(() => button.current);
  };
  const send = (line: string) => {
    sent.current = false;
    return redo.mutateAsync({ item, line, changed_at: item.changed_at }).then(
      () => {
        sent.current = true;
        setLine("");
        setOpen(false);
        setToast({ message: "Sent back to the agent." });
        onSent();
      },
      (error: Error) => {
        // The item changed meanwhile, so this button and its form unmount: say it in a toast. Focus goes to the item
        // for now, and on to the agent chip once the new turn renders, as after a send (`onSent`).
        if (error instanceof ApiProblem && error.code === "nothing_to_redo") {
          setLine("");
          setOpen(false);
          setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });
          focusAfterRender(() => document.querySelector<HTMLElement>("[data-item-pane]"));
          onSent();
        }
      },
    );
  };

  return (
    <>
      <button
        ref={button}
        type="button"
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => {
          redo.reset();
          sent.current = false;
          setOpen(true);
        }}
        className={chipClass}
      >
        Changes asked…
      </button>
      <PopoverSheet
        title="Changes asked"
        triggerRef={button}
        isOpen={open}
        onClose={() => {
          if (!sent.current) close();
        }}
        placement="bottom start"
        size="narrow"
      >
        <ChangesAskedForm
          stage={item.stage}
          pending={redo.isPending}
          error={redo.error}
          line={line}
          onLineChange={setLine}
          onSend={(text) => void send(text)}
          onCancel={() => {
            setLine("");
            close();
          }}
        />
      </PopoverSheet>
    </>
  );
}

/** The form that sends the work back: what is wrong, required. The caller holds its draft. */
function ChangesAskedForm({
  stage,
  pending,
  error,
  line,
  onLineChange,
  onSend,
  onCancel,
}: {
  stage: Item["stage"];
  pending: boolean;
  error: Error | null;
  line: string;
  onLineChange: (line: string) => void;
  onSend: (line: string) => void;
  onCancel: () => void;
}) {
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (line.trim() !== "" && !pending) onSend(line);
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      {stage && <p className="text-sm">An agent brought this to: {STAGE_LABELS[stage]}.</p>}
      <TextField value={line} onChange={onLineChange} isRequired className="flex flex-col gap-1">
        <Label className={labelClass}>What's wrong</Label>
        <TextArea rows={3} className={fieldClass} />
      </TextField>
      <div className="flex gap-2 max-sm:grid max-sm:grid-cols-2">
        <Button
          type="submit"
          isPending={pending}
          isDisabled={line.trim() === ""}
          className={`${compactButtonClass.primary} ${focusClass}`}
        >
          <Saving pending={pending} />
          Send back
        </Button>
        <Button onPress={onCancel} className={`${compactButtonClass.quiet} ${focusClass}`}>
          Cancel
        </Button>
      </div>
      {error && (
        <>
          <p role="alert" className="text-sm text-overdue-ink">
            {itemProblem(error)}
          </p>
          <RequestId error={error} />
        </>
      )}
    </form>
  );
}

/** The banner of an item held with the note it was split from: who holds the note and since when, and a link to it. */
function HeldWithNoteBanner({ item, held }: { item: Item; held: NonNullable<Item["held_with_note"]> }) {
  const overList = useOverListLink();
  const { origin } = item;
  const name = held.holder.display_name;
  return (
    <section aria-label="Who holds it" className={heldBannerClass}>
      <div className="flex min-w-0 items-start gap-2">
        <Bot aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-agent" />
        <p className="text-sm break-words">
          <b className="font-semibold">
            {origin ? (
              <>
                Held with its note,{" "}
                <Link
                  to="/teams/$team/heaps/$heap/items/$item"
                  params={{ team: origin.heap.team_slug, heap: origin.heap.slug, item: origin.key }}
                  {...overList({ team: origin.heap.team_slug, heap: origin.heap.slug }, origin.key)}
                  className="text-accent-ink underline"
                >
                  “{origin.title}”
                </Link>
                ,
              </>
            ) : (
              "Held with the note it was split from,"
            )}{" "}
            which {name}'s agent has since {held.opened_label}.
          </b>{" "}
          Only {name} can change it until that turn ends.
        </p>
      </div>
    </section>
  );
}
