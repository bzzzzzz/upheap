import { Link, type LinkProps } from "@tanstack/react-router";
import { ArrowDown, ArrowUp, Bot, Check, Eye, GripVertical } from "lucide-react";
import { animate, motion, useIsPresent, useMotionValue, type PanInfo } from "motion/react";
import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { Button, Menu, MenuTrigger } from "react-aria-components";

import type { HeapRef } from "../api/client";
import { useSavingFields } from "../api/queries/items";
import type { Item, ItemState, RankedItem, RankedList, Turn, UserRef } from "../api/schema";
import { useHeldBy, useSendWithUndo } from "./ItemTurn";
import { Kbd } from "./Kbd";
import { KindIcon, StageIcon, TargetIcon } from "./kindIcons";
import { GOAL_LABELS, STAGE_LABELS, STATE_LABELS } from "./labels";
import { MenuEntry, MenuPopover } from "./Menu";
import { TOUCH, useMedia } from "./media";
import { ParameterChips } from "./ParameterPicker";
import type { RowPlace } from "./placeRows";
import { formatDate } from "./reminders";
import { Saving } from "./Saving";
import { TagChips } from "./TagChips";
import { useFocusAfterRender } from "./useFocusAfterRender";
import { avatarClass, initials } from "./userName";

/**
 * Changes an item's state from the list, and says so with an undo toast. `onError` runs if it fails, for a row to
 * come back from a swipe.
 */
export type ChangeState = (item: Item, state: ItemState, onError?: () => void) => void;

/**
 * The list's tag and parameter filters as a row's chips use them: what is on, and how a chip turns its own value on
 * or off (ux.md, The list).
 */
export type RowFilters = {
  tags: ReadonlySet<string>;
  options: ReadonlySet<string>;
  toggleTag: (tagId: string) => void;
  toggleOption: (optionId: string) => void;
};

/**
 * Which heap a row is in, on a page that lists the items of several heaps: the name as the row shows it, and the heap
 * whose list it opens.
 */
export type HeapLabel = { text: string; heap: HeapRef };

/** How wide one of a row's swipe actions is, and how far right a swipe marks the item done. */
const ACTION_WIDTH = 88;
const DONE_DISTANCE = 96;

/** What marks a row's link, for moving between rows with the arrow keys. */
const ROW_LINK = "data-row-link";
/** The links of the rows on screen, but not of a row fading out after it left, which is inert. */
const LIVE_ROW_LINK = `[${ROW_LINK}]:not([inert] *)`;

/** Focuses the row link `step` rows away from `from`, across the list's sections, and returns it. */
function focusRow(from: HTMLElement, step: number) {
  const links = [...document.querySelectorAll<HTMLElement>(LIVE_ROW_LINK)];
  const row = links[links.indexOf(from) + step];
  row?.focus();
  return row;
}

/** Focuses the first row, for the arrow keys when nothing is focused yet. */
export function focusFirstRow() {
  document.querySelector<HTMLElement>(LIVE_ROW_LINK)?.focus();
}

/** Focuses the row of the item with `key`, for when its item closes. */
export function focusRowOf(key: string) {
  rowOf(key)?.focus();
}

/** The link of the row of the item with `key`, if it is in the list. */
export function rowOf(key: string) {
  return document.querySelector<HTMLElement>(`${LIVE_ROW_LINK}[${ROW_LINK}="${CSS.escape(key)}"]`);
}

/**
 * One ranked item, for reading and ordering (ux.md, The list): the main button, the title, the due chip and tags, and
 * below them why it ranks where it does. The whole row opens the item; editing happens there. A tag filters the list.
 * `selected` marks the open item's row, and `itemOpen` makes opening another one replace it in the history, so Back
 * still closes the item instead of stepping through every row looked at.
 *
 * Three fixed buttons start the row (ux.md, The list §3): the state button (Start, Unblock or Pause), Done, and the
 * robot, which sends the item to an agent one step at once, or marks that an agent has it. Done and the robot are quiet
 * until the row is hovered or focused, with a mouse. A phone shows the state button only, and swipes instead (ux.md,
 * The list): right marks the row done, left shows the other states and Agent to pick. The kind and stage icons end the
 * row.
 *
 * With `selection`, the list is in select mode (ux.md, The list §19): the first slot holds a checkbox, Done and the
 * robot are left out, swipes are off, and the row is a checkbox button in place of the link. A click toggles it, with
 * Shift it selects the rows up to it; Shift+↑ and Shift+↓ move to the next row and select it.
 *
 * With `place`, the row can be placed by hand (ux.md, The list): a wide screen shows a grip at the row's end, whose menu
 * has Move up and Move down, and drags; a touch screen lifts the row after a long press and drags it; Alt+↑ and Alt+↓
 * move it with the keyboard.
 *
 * Another page can show the row for its own list: `link` opens the item there instead of over its heap's list,
 * `heapLabel` says which heap it is in, as a link to that heap's list, and without `filters` the row shows no tag or
 * parameter chips.
 */
export function ItemRow({
  entry,
  heapRef,
  selected,
  itemOpen,
  compact = false,
  filters,
  link = { to: "/teams/$team/heaps/$heap/items/$item", params: { ...heapRef, item: entry.item.key }, search: true },
  heapLabel,
  selection,
  place,
  onChangeState,
}: {
  entry: RankedItem;
  heapRef: HeapRef;
  selected: boolean;
  itemOpen: boolean;
  compact?: boolean;
  filters?: RowFilters;
  link?: LinkProps;
  heapLabel?: HeapLabel;
  selection?: { selected: boolean; onToggle: (range: boolean) => void };
  place?: RowPlace;
  onChangeState: ChangeState;
}) {
  const { item, contributors } = entry;
  // A row that left its section, or the list, stays on screen while it fades out, and the item may already have its
  // new row in another section. The leaving one is inert, so no screen reader, focus or arrow key finds it (see
  // `LIVE_ROW_LINK`), and the item is in one place at a time.
  const present = useIsPresent();
  const showContributors = !compact && contributors.length > 0;
  const canChangeState = item.allowed_actions.includes("change_state");
  const canSend = !item.turn && item.allowed_actions.includes("send_to_agent");
  const { sendWithUndo, pending: sending } = useSendWithUndo(heapRef);
  // Whoever pressed (a button, a key, a swipe, Undo), a pending state change of this item shows in its state slot.
  const changingState = useSavingFields(heapRef, item.key).has("state");
  const focusAfterRender = useFocusAfterRender();
  // One step at once, with no line. The robot turns into a mark once the list shows the turn, so the focus goes to the
  // row's link. Undo moves nothing.
  const onSend = () =>
    void sendWithUndo(item, "one", null).then((saved) => {
      if (saved) focusAfterRender(() => rowOf(item.key));
    });
  const onMarkDone = () => onChangeState(item, "done");
  // The focus follows the row into In progress, whether `s` or play started it: the row remounts there, and the focus
  // would fall to the page. A failed or cancelled start forgets it, so a later start from elsewhere doesn't pull the
  // focus into the list.
  const onStart = () => {
    refocusAfterStart = item.key;
    onChangeState(item, "in_progress", () => (refocusAfterStart = undefined));
  };
  const onOpen = () => onChangeState(item, "open");
  const startable = item.state === "open" || item.state === "blocked";
  const blockable = canChangeState && (item.state === "open" || item.state === "in_progress");
  const touch = useMedia(TOUCH);
  // A row lifted by a long press doesn't swipe.
  const swipe = useSwipe(
    canChangeState && touch && !selection && place?.lift == null,
    ACTION_WIDTH * (canSend ? 3 : 2),
    (state, onError) => onChangeState(item, state, onError),
  );

  const onKeyDown = (event: KeyboardEvent<HTMLAnchorElement>) => {
    if (place && event.altKey && !event.metaKey && !event.ctrlKey && !event.shiftKey) {
      const delta = event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
      if (delta !== 0) {
        event.preventDefault();
        if (delta < 0 ? place.canMoveUp : place.canMoveDown) place.onMove(delta, true);
        return;
      }
    }
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      focusRow(event.currentTarget, event.key === "ArrowDown" ? 1 : -1);
    } else if (event.key === "x" && canChangeState) {
      event.preventDefault();
      // The row goes away, so the next one takes the focus.
      focusRow(event.currentTarget, 1);
      onMarkDone();
    } else if (event.key === "b" && blockable) {
      event.preventDefault();
      // The row goes away, so the next one takes the focus.
      focusRow(event.currentTarget, 1);
      onChangeState(item, "blocked");
    } else if (event.key === "s" && canChangeState && startable) {
      event.preventDefault();
      onStart();
    } else if (event.key === "a" && canSend && !sending) {
      event.preventDefault();
      onSend();
    }
  };

  const onSelectKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const next = focusRow(event.currentTarget, event.key === "ArrowDown" ? 1 : -1);
      if (event.shiftKey && next?.getAttribute("aria-checked") === "false") next.click();
    }
  };

  // What a screen reader hears after the title. The icons are for the eye.
  const agentDoing =
    item.agent_state === "running"
      ? "running now"
      : item.agent_state === "blocked"
        ? "waits until unblocked"
        : item.turn?.watch
          ? `watching pull request ${item.turn.watch.number}`
          : item.agent_state;
  const heldBy = useHeldBy(item);
  // Who holds an item with no turn of its own through the note it was split from.
  const heldWithNote = item.held_with_note?.holder ?? null;
  const readAloud = (
    <span className="sr-only">
      {item.kind === "task" && ", task"}
      {item.kind === "reminder" && ", reminder"}
      {item.state === "blocked" && (item.blocked_reason ? `, blocked: ${item.blocked_reason}` : ", blocked")}
      {item.stage && item.stage !== "as_written" && `, ${STAGE_LABELS[item.stage].toLowerCase()}`}
      {item.step_progress && `, ${item.step_progress.ticked} of ${item.step_progress.total} steps ticked`}
      {item.waits_for_you && ", waits for you"}
      {item.turn && heldBy ? (
        `, with ${heldBy.display_name}'s agent, ${heldDoing(item, heldBy, "pull request ")}, going to ${GOAL_LABELS[item.turn.going_to]}`
      ) : (
        <>
          {item.turn &&
            (item.agent_state === "running" ||
              item.agent_state === "queued" ||
              item.agent_state === "blocked" ||
              item.agent_state === "watching") &&
            `, with an agent, ${agentDoing}, going to ${GOAL_LABELS[item.turn.going_to]}`}
          {item.agent_state === "stuck" && ", agent stuck"}
        </>
      )}
      {heldWithNote && `, held with its note by ${heldWithNote.display_name}'s agent`}
    </span>
  );
  const coverClass =
    "min-w-0 text-left font-medium break-words outline-none after:absolute after:inset-0 after:content-['']";
  // A long press on a row that lifts opens no link menu or callout.
  const linkClass = place && touch ? `${coverClass} [-webkit-touch-callout:none]` : coverClass;

  return (
    // `isolate` makes the row its own stacking context: the buttons' and chips' z-10 lifts them over the row's link,
    // not over the page's sticky bars.
    <motion.li
      ref={place?.rowRef}
      layout="position"
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.25 }}
      inert={!present}
      aria-hidden={present ? undefined : true}
      // A lifted row follows the pointer over the others, with its shadow showing.
      style={place?.lift == null ? undefined : { y: place.lift }}
      className={`relative isolate rounded-lg has-[[data-row-link]:focus-visible]:outline-2 lg:pointer-fine:scroll-mb-12 has-[[data-row-link]:focus-visible]:outline-accent ${
        place?.lift == null ? "overflow-hidden" : "z-10 shadow-lg"
      }`}
    >
      {swipe.showActions && (
        <SwipeActions
          item={item}
          open={swipe.open}
          canSend={canSend}
          onPick={swipe.pick}
          onSend={() => {
            swipe.close();
            onSend();
          }}
        />
      )}
      <motion.div
        {...swipe.dragProps}
        {...(place && touch ? { ...place.press, onContextMenu: (event: MouseEvent) => event.preventDefault() } : {})}
        className={`group/row relative flex items-center gap-3 px-2 py-2.5 pointer-coarse:py-3 ${
          selected || selection?.selected ? "bg-accent-soft" : "bg-canvas hover:bg-sunken"
        }`}
      >
        {/* Three fixed slots, so titles line up whether or not the item can be changed or sent. A phone keeps the state
            button: it swipes instead. */}
        <span className="flex shrink-0 items-center gap-3 pointer-coarse:gap-5 max-sm:gap-0">
          <span className="size-6 shrink-0">
            {selection ? (
              <span
                aria-hidden="true"
                className={`flex size-6 items-center justify-center rounded-md border-2 ${
                  selection.selected ? "border-accent bg-accent text-canvas" : "border-line-strong bg-surface"
                }`}
              >
                {selection.selected && <Check className="size-4" strokeWidth={3} />}
              </span>
            ) : (
              canChangeState &&
              (item.state === "open" ? (
                <StartButton item={item} busy={changingState} onPress={onStart} />
              ) : item.state === "blocked" ? (
                <UnblockButton item={item} busy={changingState} onPress={onOpen} />
              ) : (
                item.state === "in_progress" && <PauseButton item={item} busy={changingState} onPress={onOpen} />
              ))
            )}
          </span>
          <span className="size-6 shrink-0 max-sm:hidden">
            {!selection && canChangeState && <DoneButton item={item} onPress={onMarkDone} />}
          </span>
          <span className="relative size-6 shrink-0 max-sm:hidden">
            {!selection &&
              (item.turn || heldWithNote ? (
                <RobotMark
                  item={item}
                  turn={item.turn}
                  heldBy={heldBy ?? heldWithNote}
                  link={link}
                  itemOpen={itemOpen}
                />
              ) : (
                canSend && <RobotButton item={item} sending={sending} onPress={onSend} />
              ))}
          </span>
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            {/* Where the end of the row is tight, a dot says it; the words are in the link's name. */}
            {item.waits_for_you && (
              <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-accent sm:hidden" />
            )}
            {/* The same slot says an agent has the item, with a mark: the two never show together. */}
            {item.turn
              ? (heldBy ||
                  item.agent_state === "running" ||
                  item.agent_state === "queued" ||
                  item.agent_state === "blocked" ||
                  item.agent_state === "watching") && <PhoneMark item={item} turn={item.turn} heldBy={heldBy} />
              : heldWithNote && <PhoneMark item={item} turn={null} heldBy={heldWithNote} />}
            {/* The link covers the whole row, under the buttons and tags. */}
            {selection ? (
              <button
                type="button"
                role="checkbox"
                aria-checked={selection.selected}
                onClick={(event) => selection.onToggle(event.shiftKey)}
                onKeyDown={onSelectKeyDown}
                {...{ [ROW_LINK]: item.key }}
                className={coverClass}
              >
                {item.title}
                {readAloud}
              </button>
            ) : (
              <Link
                {...link}
                replace={itemOpen}
                state={(prev) => ({
                  ...prev,
                  // A child's item opens over the list outside select mode.
                  ...(heapLabel !== undefined && { selecting: undefined }),
                  closesBack: itemOpen ? prev.closesBack : true,
                })}
                // The item opens over the list, which stays mounted, so the page keeps its place rather than going back
                // to the top as a move to another page does.
                resetScroll={false}
                onKeyDown={onKeyDown}
                // A swipe moves the row, not a dragged copy of the link.
                draggable={false}
                {...{ [ROW_LINK]: item.key }}
                aria-current={selected ? "true" : undefined}
                className={linkClass}
              >
                {item.title}
                {readAloud}
              </Link>
            )}
            {item.step_progress && (
              <span aria-hidden="true" className="text-xs text-muted tabular-nums">
                {item.step_progress.ticked}/{item.step_progress.total}
              </span>
            )}
            {item.due && <DueChip due={item.due} />}
            {filters && <TagChips tags={item.tags} active={filters.tags} onToggle={filters.toggleTag} />}
            {filters && (
              <ParameterChips
                parameters={item.parameters}
                active={filters.options}
                onToggle={filters.toggleOption}
                className="hidden lg:inline-flex"
              />
            )}
            {heapLabel && <HeapLink label={heapLabel} plain={!!selection} className="max-sm:hidden" />}
          </div>
          {showContributors ? (
            <p className="mt-0.5 text-xs text-muted">
              {heapLabel && (
                <span className="sm:hidden">
                  <HeapLink label={heapLabel} plain={!!selection} /> ·{" "}
                </span>
              )}
              {contributors.map((c) => c.label).join(" · ")}
            </p>
          ) : (
            // On a phone the heap label has the second line to itself.
            heapLabel && (
              <p className="mt-0.5 text-xs text-muted sm:hidden">
                <HeapLink label={heapLabel} plain={!!selection} />
              </p>
            )
          )}
          {/* Under the contributors on a phone or tablet, where the first line has no room for them. */}
          {filters && (
            <ParameterChips
              parameters={item.parameters}
              active={filters.options}
              onToggle={filters.toggleOption}
              className="mt-1 flex lg:hidden"
            />
          )}
        </div>
        {!selection && canChangeState && (
          // The keys that work on the focused row, on a wide screen. The rows keep clear of the hint bar under the list
          // (scroll-mb) as the arrow keys move.
          <span
            aria-hidden="true"
            className="hidden shrink-0 items-center gap-1 lg:pointer-fine:group-has-[[data-row-link]:focus-visible]/row:inline-flex"
          >
            {startable && <Kbd title="Start">S</Kbd>}
            {blockable && <Kbd title="Block">B</Kbd>}
            <Kbd title="Mark done">X</Kbd>
          </span>
        )}
        {item.waits_for_you && (
          <span aria-hidden="true" className="hidden shrink-0 text-xs font-semibold text-accent-ink sm:inline">
            waits for you
          </span>
        )}
        {/* Quiet marks at the end, in fixed slots so they line up: the kind (a note has none) and the stage. */}
        <span className="flex shrink-0 items-center gap-1.5">
          <span className="flex w-3.5 justify-center">
            <KindIcon kind={item.kind} />
          </span>
          <span className="flex w-3.5 justify-center">
            <StageIcon stage={item.stage} />
          </span>
        </span>
        {place && !touch && <RowGrip item={item} place={place} />}
      </motion.div>
    </motion.li>
  );
}

/**
 * A wide screen's grip for placing a row (ux.md, The list): quiet until the row is hovered or has focus, above the row's
 * link so pressing it never opens the item. Dragging it moves the row; a click or Enter opens a menu with Move up and
 * Move down.
 */
function RowGrip({ item, place }: { item: Item; place: RowPlace }) {
  const [open, setOpen] = useState(false);
  const name = `Move “${item.title}”`;
  // The button under it stops a press from bubbling, so the drag starts on the way down. The menu's popover is in this
  // tree too, though not in this element: a press in it is not a press on the grip.
  const { onPointerDown, onPointerUp, onPointerCancel, ...gripProps } = place.grip;
  // React Aria opens the menu as a mouse press starts, but that press may be the start of a drag. The request waits
  // here until the press ends without having dragged. This is the grip's own element, not the button, because the
  // drag's pointer capture keeps the button from seeing the press end.
  const pressing = useRef(false);
  const requested = useRef(false);
  return (
    <span
      {...gripProps}
      onPointerDownCapture={(event) => {
        if (!event.currentTarget.contains(event.target as Node)) return;
        pressing.current = event.pointerType === "mouse" || event.pointerType === "pen";
        requested.current = false;
        onPointerDown(event);
      }}
      onPointerUp={(event) => {
        onPointerUp(event);
        if (pressing.current && requested.current && !place.dragged()) setOpen(true);
        pressing.current = false;
        requested.current = false;
      }}
      onPointerCancel={(event) => {
        onPointerCancel(event);
        pressing.current = false;
        requested.current = false;
      }}
      data-row-grip
      className={`relative z-10 -mr-1 flex size-6 shrink-0 touch-none items-center justify-center text-muted opacity-0 group-focus-within/row:opacity-100 group-hover/row:opacity-100 ${
        place.lift === null ? "cursor-grab" : "cursor-grabbing opacity-100"
      }`}
    >
      <MenuTrigger
        isOpen={open}
        onOpenChange={(next) => {
          if (next && pressing.current) requested.current = true;
          else setOpen(next);
        }}
      >
        <Button
          aria-label={name}
          className="flex size-6 items-center justify-center rounded-md outline-none hover:bg-sunken data-[focus-visible]:outline-2 data-[focus-visible]:outline-accent"
        >
          <GripVertical aria-hidden="true" className="size-4" />
        </Button>
        <MenuPopover placement="bottom end">
          <Menu aria-label={name} className="outline-none">
            {place.canMoveUp && (
              <MenuEntry id="move-up" icon={ArrowUp} onAction={() => place.onMove(-1, false)}>
                Move up
              </MenuEntry>
            )}
            {place.canMoveDown && (
              <MenuEntry id="move-down" icon={ArrowDown} onAction={() => place.onMove(1, false)}>
                Move down
              </MenuEntry>
            )}
          </Menu>
        </MenuPopover>
      </MenuTrigger>
    </span>
  );
}

/**
 * A reminder still to come, in the group under the list (ux.md, The list §16): the reminder mark, the title, the date
 * it joins the list and its tags. No state button or swipe: it isn't in the ranking yet, and opening it is how its date
 * is changed.
 */
export function ComingRow({
  item,
  heapRef,
  selected,
  itemOpen,
  filters,
  link = { to: "/teams/$team/heaps/$heap/items/$item", params: { ...heapRef, item: item.key }, search: true },
  heapLabel,
}: {
  item: Item;
  heapRef: HeapRef;
  selected: boolean;
  itemOpen: boolean;
  filters: RowFilters;
  /** Opens the item somewhere other than over its heap's list, as `ItemRow`'s `link` does. */
  link?: LinkProps;
  heapLabel?: HeapLabel;
}) {
  const onKeyDown = (event: KeyboardEvent<HTMLAnchorElement>) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      focusRow(event.currentTarget, event.key === "ArrowDown" ? 1 : -1);
    }
  };
  return (
    // Its own stacking context, as ItemRow's.
    <li className="relative isolate rounded-lg has-[[data-row-link]:focus-visible]:outline-2 lg:pointer-fine:scroll-mb-12 has-[[data-row-link]:focus-visible]:outline-accent">
      <div
        className={`flex items-center gap-3 px-2 py-2.5 pointer-coarse:py-3 ${
          selected ? "bg-accent-soft" : "bg-canvas hover:bg-sunken"
        }`}
      >
        <span className="flex w-3.5 shrink-0 justify-center">
          <KindIcon kind={item.kind} />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            {item.waits_for_you && (
              <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-accent sm:hidden" />
            )}
            <Link
              {...link}
              replace={itemOpen}
              state={(prev) => ({ ...prev, selecting: undefined, closesBack: itemOpen ? prev.closesBack : true })}
              resetScroll={false}
              onKeyDown={onKeyDown}
              {...{ [ROW_LINK]: item.key }}
              aria-current={selected ? "true" : undefined}
              className="min-w-0 font-medium break-words outline-none after:absolute after:inset-0 after:content-['']"
            >
              {item.title}
              <span className="sr-only">
                , reminder
                {item.waits_for_you && ", waits for you"}
              </span>
            </Link>
            {item.due && (
              <span className="rounded-md bg-sunken px-1.5 text-xs text-ink-soft">
                <span className="sr-only">Joins the list on </span>
                {formatDate(item.due.date)}
              </span>
            )}
            <TagChips tags={item.tags} active={filters.tags} onToggle={filters.toggleTag} />
            {heapLabel && <HeapLink label={heapLabel} />}
          </div>
        </div>
        {item.waits_for_you && (
          <span aria-hidden="true" className="hidden shrink-0 text-xs font-semibold text-accent-ink sm:inline">
            waits for you
          </span>
        )}
      </div>
    </li>
  );
}

/**
 * The name of the heap a row is in, as a link to that heap's list in its own view. It sits above the row's link, so a
 * click on the name opens the heap and a click anywhere else on the row opens the item. Closed's rows use it too. Muted, as the row's other
 * quiet text, until hovered. The padding widens what a finger can hit without moving the text.
 */
export function HeapLink({ label, plain, className = "" }: { label: HeapLabel; plain?: boolean; className?: string }) {
  // In select mode a tap anywhere on the row selects it, the name too, so the name is plain text.
  if (plain) return <span className={`text-xs text-muted ${className}`}>{label.text}</span>;
  return (
    <Link
      to="/teams/$team/heaps/$heap"
      params={label.heap}
      aria-label={`Open heap ${label.text}`}
      // A swipe moves the row, not a dragged copy of the link.
      draggable={false}
      className={`relative z-10 -mx-1 -my-1 rounded-sm px-1 py-1 text-xs text-muted outline-none hover:text-ink hover:underline focus-visible:outline-2 focus-visible:outline-accent ${className}`}
    >
      {label.text}
    </Link>
  );
}

/**
 * The row's swipe: dragged right past `DONE_DISTANCE` it slides away and marks the item done; dragged left it stays
 * open on its actions until one is picked or the row is tapped. A tap right after a drag doesn't open the item.
 */
function useSwipe(enabled: boolean, actionsWidth: number, change: (state: ItemState, onError: () => void) => void) {
  const x = useMotionValue(0);
  const [open, setOpen] = useState(false);
  // The actions are drawn only while the row moves or is open, so their colours never edge a row at rest.
  const [moving, setMoving] = useState(false);
  const dragged = useRef(false);
  const settle = (to: number) => animate(x, to, { type: "spring", bounce: 0, duration: 0.3 });
  const close = () => {
    setOpen(false);
    void settle(0).then(() => setMoving(false));
  };

  const onDragEnd = (event: globalThis.MouseEvent | TouchEvent | PointerEvent, info: PanInfo) => {
    window.setTimeout(() => (dragged.current = false));
    if (info.offset.x > DONE_DISTANCE) {
      const width = (event.target as HTMLElement | null)?.closest("li")?.offsetWidth ?? 400;
      void animate(x, width, { duration: 0.2 }).then(() => change("done", close));
    } else if (info.offset.x < -actionsWidth / 3 || (open && info.offset.x < 0)) {
      setOpen(true);
      void settle(-actionsWidth);
    } else {
      close();
    }
  };

  // Taps while open close the row instead of opening the item.
  const onClickCapture = (event: MouseEvent) => {
    if (dragged.current || open) {
      event.preventDefault();
      event.stopPropagation();
      if (open) close();
    }
  };

  return {
    enabled,
    open,
    showActions: enabled && (moving || open),
    close,
    pick: (state: ItemState) => {
      close();
      change(state, close);
    },
    dragProps: enabled
      ? {
          style: { x, touchAction: "pan-y" },
          drag: "x" as const,
          dragDirectionLock: true,
          dragConstraints: { left: -actionsWidth, right: 0 },
          dragElastic: { left: 0.1, right: 0.7 },
          dragMomentum: false,
          onDragStart: () => {
            dragged.current = true;
            setMoving(true);
          },
          onDragEnd,
          onClickCapture,
        }
      : {},
  };
}

/**
 * What a swipe shows under the row: Done on the left, for a swipe right; on the right, the two states besides open
 * and done, with Open in place of the one the item is in already, and Agent when the item can be sent.
 */
function SwipeActions({
  item,
  open,
  canSend,
  onPick,
  onSend,
}: {
  item: Item;
  open: boolean;
  canSend: boolean;
  onPick: (state: ItemState) => void;
  onSend: () => void;
}) {
  const states: ItemState[] = [
    item.state === "in_progress" ? "open" : "in_progress",
    item.state === "blocked" ? "open" : "blocked",
  ];
  const actionClass = `text-sm font-semibold text-canvas`;
  return (
    <div className="absolute inset-0 flex">
      <div aria-hidden="true" className="flex flex-1 items-center bg-done pl-5 text-sm font-semibold text-canvas">
        Done
      </div>
      {/* Out of the tab order and hidden from screen readers until the row is open; the item pane has them too. */}
      <div inert={!open} className="flex flex-1 justify-end">
        {canSend && (
          <button
            type="button"
            onClick={onSend}
            style={{ width: ACTION_WIDTH }}
            className={`${actionClass} bg-ink-soft`}
          >
            Agent
          </button>
        )}
        {states.map((state) => (
          <button
            key={state}
            type="button"
            onClick={() => onPick(state)}
            style={{ width: ACTION_WIDTH }}
            className={`${actionClass} ${state === "blocked" ? "bg-overdue-ink" : "bg-accent"}`}
          >
            {STATE_LABELS[state]}
          </button>
        ))}
      </div>
    </div>
  );
}

/** A due time as the server labels it. Only an exact due time says "Due", and only it can be overdue. */
export function DueChip({ due }: { due: NonNullable<Item["due"]> }) {
  return (
    <span
      className={
        due.overdue
          ? "rounded-md bg-overdue-soft px-1.5 text-xs font-medium text-overdue-ink"
          : "rounded-md bg-sunken px-1.5 text-xs text-ink-soft"
      }
    >
      {due.overdue ? "Overdue · " : due.firm ? "Due " : ""}
      {due.label}
    </span>
  );
}

/**
 * A slot's button: a 22 px mark with a hit area bigger than the slot, 44 px to a finger. Above the row's link, so a tap
 * on it doesn't open the item.
 */
const BUTTON =
  "relative z-10 -m-1 flex size-8 shrink-0 items-center justify-center rounded-full p-1 pointer-coarse:-m-2.5 pointer-coarse:size-11 pointer-coarse:p-2.5";

/** Muted until the row is hovered or has focus within, then lit; a finger has no hover, so it is always lit. */
const DONE_QUIET = "text-muted group-hover/row:text-done group-focus-within/row:text-done pointer-coarse:text-done";
const ROBOT_QUIET = "text-muted group-hover/row:text-ink group-focus-within/row:text-ink pointer-coarse:text-ink";

/** The way to start an open item: a circle with a play mark. */
function StartButton({ item, busy, onPress }: { item: Item; busy: boolean; onPress: () => void }) {
  return (
    <button
      type="button"
      // Not `disabled`, so a row's button keeps the focus it has while its change saves.
      onClick={busy ? undefined : onPress}
      aria-disabled={busy || undefined}
      aria-busy={busy || undefined}
      aria-label={`Start ${item.title}`}
      title="Start"
      className={`${BUTTON} text-ink hover:text-accent`}
    >
      <Saving pending={busy} />
      <svg viewBox="0 0 24 24" aria-hidden="true" className={busy ? "hidden" : "size-[22px]"}>
        <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" strokeWidth="2" />
        <path
          d="M10 8.5v7l5.5-3.5z"
          fill="currentColor"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    </button>
  );
}

/**
 * The way to unblock a blocked item, to open: a closed padlock in a circle, in the blocked colour the swipe's Blocked
 * uses, the row's one sign that it waits on something. Its tooltip carries the reason in words, when there is one. It
 * is drawn open while the row is hovered or focused, and always with a finger.
 */
function UnblockButton({ item, busy, onPress }: { item: Item; busy: boolean; onPress: () => void }) {
  const opens = "hidden group-hover/row:inline group-focus-within/row:inline pointer-coarse:inline";
  const closes = "group-hover/row:hidden group-focus-within/row:hidden pointer-coarse:hidden";
  return (
    <button
      type="button"
      // Not `disabled`, so a row's button keeps the focus it has while its change saves.
      onClick={busy ? undefined : onPress}
      aria-disabled={busy || undefined}
      aria-busy={busy || undefined}
      aria-label={`Unblock ${item.title}`}
      title={item.blocked_reason ? `Unblock. Blocked: ${item.blocked_reason}` : "Unblock"}
      className={`${BUTTON} text-overdue-ink`}
    >
      <Saving pending={busy} />
      <svg viewBox="0 0 24 24" aria-hidden="true" className={busy ? "hidden" : "size-[22px]"}>
        <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" strokeWidth="2" />
        <rect x="8.5" y="11.5" width="7" height="5" rx="1" fill="currentColor" />
        <path
          d="M10 11.5V10a2 2 0 0 1 4 0v1.5"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          className={closes}
        />
        <path
          d="M10 11.5V10a2 2 0 0 1 3.7-1"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          className={opens}
        />
      </svg>
    </button>
  );
}

/** The way to put an in-progress item back to open: an accent circle, lightly filled, with two pause bars. */
function PauseButton({ item, busy, onPress }: { item: Item; busy: boolean; onPress: () => void }) {
  return (
    <button
      type="button"
      // Not `disabled`, so a row's button keeps the focus it has while its change saves.
      onClick={busy ? undefined : onPress}
      aria-disabled={busy || undefined}
      aria-busy={busy || undefined}
      aria-label={`Pause ${item.title}`}
      title="Back to open"
      className={`${BUTTON} text-accent`}
    >
      <Saving pending={busy} />
      <svg viewBox="0 0 24 24" aria-hidden="true" className={busy ? "hidden" : "size-[22px]"}>
        <circle cx="12" cy="12" r="9" fill="currentColor" fillOpacity="0.15" stroke="currentColor" strokeWidth="2" />
        <path d="M10 9v6M14 9v6" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
      </svg>
    </button>
  );
}

/** A circle with a check, for marking an item done. Quiet until the row is hovered or focused, with a mouse. */
function DoneButton({ item, onPress }: { item: Item; onPress: () => void }) {
  return (
    <button
      type="button"
      onClick={onPress}
      aria-label={`Mark ${item.title} done`}
      title="Mark done"
      className={`${BUTTON} ${DONE_QUIET} hover:bg-done/15`}
    >
      <svg viewBox="0 0 24 24" aria-hidden="true" className="size-[22px]">
        <circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" strokeWidth="2" />
        <path
          d="m8 12.5 2.5 2.5 5.5-5.5"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    </button>
  );
}

/** The way to send an item to an agent, one step at once. Quiet until the row is hovered or focused, with a mouse. */
function RobotButton({ item, sending, onPress }: { item: Item; sending: boolean; onPress: () => void }) {
  return (
    <button
      type="button"
      onClick={onPress}
      disabled={sending}
      aria-busy={sending || undefined}
      aria-label={`Send ${item.title} to an agent`}
      title="Send to an agent"
      className={`${BUTTON} ${ROBOT_QUIET} hover:bg-sunken`}
    >
      <Saving pending={sending} />
      {!sending && <Bot aria-hidden="true" className="size-5" />}
    </button>
  );
}

/** What the turn of an item held by someone else is doing, for its mark's tooltip and the row's spoken name. */
function heldDoing(item: Item, heldBy: UserRef, pr: "PR #" | "pull request "): string {
  switch (item.agent_state) {
    case "running":
      return "in a run";
    case "queued":
      return "queued";
    case "blocked":
      return "waits until unblocked";
    case "waits":
      return `waits for ${heldBy.display_name}`;
    case "watching":
      return item.turn?.watch ? `watching ${pr}${item.turn.watch.number}` : "watching";
    case "stuck":
      return "stuck";
    case "none":
      return "";
  }
}

/** The holder's initials in a pill in their avatar colour, for the mark of an item someone else's agent holds. */
function Initials({ user, className }: { user: UserRef; className: string }) {
  return (
    <span className={`${avatarClass(user.id)} flex items-center justify-center rounded-full font-bold ${className}`}>
      {initials(user.display_name)}
    </span>
  );
}

/**
 * Says an agent has the item: a blue robot on a blue tint, so it reads as on in either theme, apart from the quiet robot
 * that sends and from the accent that marks in progress. A run that is live turns the tile solid. An accent dot says the
 * agent waits for the person, and a badge in the corner says where the turn goes, or an eye that it watches a pull
 * request. When someone else's agent holds the item, the badge is their initials in their avatar colour, and the top
 * right says what the turn does: a grey dot while it waits, a red one while it is stuck, an eye while it watches (ux.md,
 * The list §14). An item held with its note has no turn: the mark is the same without the dot, the eye or the
 * state, and its tooltip says the note holds it. The tooltip is for the mouse; the
 * row's own link says the same in words. The tile is a second link to the item, above the row's link so the tooltip
 * shows, and a click on it opens the item as a click on the row does. Only the row's link takes the focus.
 */
function RobotMark({
  item,
  turn,
  heldBy,
  link,
  itemOpen,
}: {
  item: Item;
  turn: Turn | null;
  heldBy: UserRef | null;
  link: LinkProps;
  itemOpen: boolean;
}) {
  const running = item.agent_state === "running";
  const target = turn && GOAL_LABELS[turn.going_to];
  const title = !turn
    ? `Held with its note by ${heldBy?.display_name}'s agent`
    : heldBy
      ? `With ${heldBy.display_name}'s agent, ${heldDoing(item, heldBy, "PR #")} · going to: ${target}`
      : item.agent_state === "stuck"
        ? `Agent stuck: ${turn.failed_runs} runs failed`
        : `${running ? "Running now" : item.agent_state === "queued" ? "Queued" : item.agent_state === "blocked" ? "Waits until unblocked" : turn.watch && item.agent_state === "watching" ? `Watching PR #${turn.watch.number}` : "Waits for you"} · going to: ${target}`;
  return (
    <Link
      {...link}
      replace={itemOpen}
      state={(prev) => ({ ...prev, closesBack: itemOpen ? prev.closesBack : true })}
      resetScroll={false}
      tabIndex={-1}
      aria-hidden="true"
      // A click opens the item without focusing a link a screen reader can't see; the row's link keeps the keys.
      onMouseDown={(event) => event.preventDefault()}
      title={title}
      draggable={false}
      className={`relative z-10 -m-0.5 flex size-7 items-center justify-center rounded-lg ${
        running ? "bg-agent text-canvas" : "bg-agent-soft text-agent"
      }`}
    >
      <Bot className={running ? "size-5" : "size-5 fill-agent/20"} />
      {heldBy ? (
        <>
          {item.agent_state === "waits" && <span className="absolute top-0 right-0 size-2 rounded-full bg-muted" />}
          {item.agent_state === "stuck" && (
            <span className="absolute top-0 right-0 size-2 rounded-full bg-overdue-ink" />
          )}
          {item.agent_state === "watching" && (
            <span className="absolute -top-1 -right-1 flex size-3.5 items-center justify-center rounded-full bg-canvas">
              <Eye className="size-[11px] text-agent" />
            </span>
          )}
          <Initials
            user={heldBy}
            className="absolute -right-1.5 -bottom-1.5 h-3.5 min-w-3.5 border-2 border-canvas px-0.5 text-[9px] leading-none"
          />
        </>
      ) : (
        <>
          {item.waits_for_you && <span className="absolute top-0 right-0 size-2 rounded-full bg-accent" />}
          <span className="absolute -right-1 -bottom-1 flex size-3.5 items-center justify-center rounded-full bg-canvas">
            {item.agent_state === "watching" ? (
              <Eye className="size-[11px] text-agent" />
            ) : (
              turn && <TargetIcon goal={turn.going_to} className="size-[11px] text-agent" />
            )}
          </span>
        </>
      )}
    </Link>
  );
}

/**
 * The phone's mark for an item with an agent, in the dot's slot before the title: a small robot, on a solid tile while
 * a run is live, then where the turn goes, or an eye while it watches a pull request. For an item someone else's agent
 * holds it shows in every agent state, and the holder's initials stand in place of where the turn goes (ux.md, The
 * list §14). An item held with its note has no turn: the mark is the robot and the holder's initials.
 */
function PhoneMark({ item, turn, heldBy }: { item: Item; turn: Turn | null; heldBy: UserRef | null }) {
  return (
    <span aria-hidden="true" className="flex shrink-0 items-center gap-1 sm:hidden">
      {item.agent_state === "running" ? (
        <span className="flex size-4 items-center justify-center rounded bg-agent text-canvas">
          <Bot className="size-3" />
        </span>
      ) : (
        <Bot className="size-3.5 text-agent" />
      )}
      {heldBy ? (
        <Initials user={heldBy} className="h-4 min-w-4 px-1 text-[9px] leading-none" />
      ) : item.agent_state === "watching" ? (
        <Eye className="size-[13px] text-agent" />
      ) : (
        turn && <TargetIcon goal={turn.going_to} className="size-[13px] text-agent" />
      )}
    </span>
  );
}

/** The key of the item `s` or play just started, so its row gets the focus back once it has moved (see below). */
let refocusAfterStart: string | undefined;

/**
 * Gives the focus back to the row `s` or play started. Starting moves the row to another section, so it remounts and the
 * focus falls to the page. Call it with the list, so it runs after the render that shows the item in progress.
 */
export function useRefocusStartedRow(list: Pick<RankedList, "pinned" | "ranked" | "blocked"> | undefined) {
  useEffect(() => {
    const key = refocusAfterStart;
    if (key === undefined || !list) return;
    const entry = [...list.pinned, ...list.ranked, ...list.blocked].find((e) => e.item.key === key);
    if (entry?.item.state !== "in_progress") return;
    refocusAfterStart = undefined;
    // The row that had the focus may still be on screen for its exit animation: the new one takes over from it.
    const focused = document.activeElement;
    if (focused === document.body || focused?.getAttribute(ROW_LINK) === key) focusRowOf(key);
  }, [list]);
}
