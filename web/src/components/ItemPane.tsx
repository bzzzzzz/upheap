import type { HistoryState } from "@tanstack/history";
import { Link, type LinkProps, useNavigate, useRouter, useRouterState } from "@tanstack/react-router";
import { Check, ChevronDown, ChevronUp, Link as LinkIcon, Maximize2, Minimize2, X } from "lucide-react";
import { motion, useDragControls, type PanInfo } from "motion/react";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";

import { isNotFound, type HeapRef } from "../api/client";
import type { Item, ItemPatchRequest, ItemState, RankedItem, RankedList } from "../api/schema";
import { useItem, useSavingFields, useUpdateItem } from "../api/queries/items";
import { useMe } from "../api/queries/me";
import { gerund, takesBack } from "./agentConfirm";
import { HistoryDisclosure } from "./AuditHistory";
import { borderedClass, buttonClass } from "./buttons";
import { InlineConfirm } from "./InlineConfirm";
import { ContextDraft, type FlushDraft } from "./contextDraft";
import { shortLink, useCopyText } from "./copyLink";
import { ItemContext } from "./ItemContext";
import { ItemFieldList } from "./ItemFieldList";
import { itemProblem } from "./itemProblems";
import { ItemActions } from "./ItemMore";
import { SplitNoteDialog } from "./SplitNote";
import { ItemComments } from "./ItemComments";
import { ItemDocuments } from "./ItemDocuments";
import { ItemBecame } from "./ItemBecame";
import { ItemQuestions, useItemWaits, WaitsForYou } from "./ItemQuestions";
import { HeldBanner } from "./ItemTurn";
import { ItemRuns } from "./ItemRuns";
import { ItemSteps } from "./ItemSteps";
import { StatusLine } from "./ItemStatus";
import { isClosed } from "./labels";
import { itemAddress } from "./listView";
import { PHONE, TABLET, TOUCH, useMedia } from "./media";
import { useOverListLink } from "./overList";
import { Saving } from "./Saving";
import { Sheet } from "./Sheet";
import { useToast } from "./UndoToast";
import { useFocusAfterRender } from "./useFocusAfterRender";
import { useUserName } from "./userName";
import { RequestId } from "./RequestId";

/** How far the sheet (down) or the panel (right) is dragged by its top bar before letting go closes it. */
const CLOSE_DISTANCE = 120;
const CLOSE_SPEED = 600;

/**
 * One item over its list (ux.md, The item): a pane beside the list on a wide screen, a panel over the right of
 * the list on a tablet, with the list still live beside it, and a sheet from the bottom on a phone. Each change saves
 * as it's made. `entry` is the item's place in the list on screen, when it's there, for why it ranks where it does.
 * `previousKey` and `nextKey` are the items above and below it on screen, for walking the list without closing the
 * pane (ux.md, The item §7); `listed` is whether the item is a row on screen, a reminder to come included, which
 * has no `entry`. A page whose list holds items of several heaps gives `walkLink`, the link to the item
 * `previousKey` or `nextKey` names, which on that page is its address in the list.
 */
export function ItemPane({
  heapRef,
  itemKey,
  entry,
  section,
  listed,
  previousKey,
  nextKey,
  walkLink,
  listName,
  list,
  onClose,
}: {
  heapRef: HeapRef;
  itemKey: string;
  entry: RankedItem | undefined;
  section: string | undefined;
  listed: boolean;
  previousKey: string | undefined;
  nextKey: string | undefined;
  walkLink?: (key: string) => LinkProps;
  /** The name of the list behind the pane, for the button that closes a missing item; none where it's All items. */
  listName?: string | undefined;
  /** The ranked group on screen behind the pane, for putting an item back where it was after Reset; none where there isn't one. */
  list?: Pick<RankedList, "ranked" | "as_of"> | undefined;
  onClose: () => void;
}) {
  const item = useItem(heapRef, itemKey);
  const { data: me } = useMe();
  const navigate = useNavigate();
  const paneRef = useRef<HTMLElement>(null);
  const headingId = useId();
  const drag = useDragToClose(onClose);
  const fullScreen = useFullScreen();
  const { full } = fullScreen;
  // The ↑ or ↓ that walked to this item, so focus stays on it for the next step.
  const walkedBy = useRef<string | undefined>(undefined);

  // Focus moves to the item as it opens, so the keyboard carries on from there; Escape closes it (HeapPage).
  useEffect(() => {
    const label = walkedBy.current;
    walkedBy.current = undefined;
    const walk = label && paneRef.current?.querySelector<HTMLElement>(`[aria-label="${label}"]`);
    (walk || paneRef.current)?.focus({ preventScroll: true });
  }, [itemKey]);

  // An old handle of a moved item loads the item where it is now; the address then says where that is, on the
  // page the item is open on: its heap's, or the one `walkLink` builds addresses for.
  const loaded = item.data;
  useEffect(() => {
    if (!loaded) return;
    const team = me?.teams.find((t) => t.heaps.some((h) => h.id === loaded.heap_id));
    const heap = team?.heaps.find((h) => h.id === loaded.heap_id);
    if (!team || !heap || (team.slug === heapRef.team && heap.slug === heapRef.heap && loaded.key === itemKey)) return;
    const now = { team: team.slug, heap: heap.slug };
    void navigate({
      ...(walkLink
        ? walkLink(itemAddress(now, loaded.key))
        : { to: "/teams/$team/heaps/$heap/items/$item", params: { ...now, item: loaded.key } }),
      replace: true,
    });
  }, [loaded, me, heapRef.team, heapRef.heap, itemKey, walkLink, navigate]);

  let body: ReactNode;
  if (item.isPending) {
    body = <p className="py-12 text-center text-muted">Loading…</p>;
  } else if (item.isError) {
    body = isNotFound(item.error) ? (
      <div className="flex flex-col items-center gap-2 px-4 py-12 text-center">
        <p className="text-xs text-muted">Not found</p>
        <p className="font-semibold">This item isn't here</p>
        <p className="text-sm text-ink-soft">It doesn't exist, or it's in a heap you can't see.</p>
        <button
          type="button"
          onClick={onClose}
          className={`${buttonClass} ${borderedClass} mt-3 min-h-9 rounded-[9px] px-3.5`}
        >
          Back to {listName ?? "the list"}
        </button>
      </div>
    ) : (
      <>
        <p role="alert" className="py-12 text-center text-overdue-ink">
          {item.error.message}
        </p>
        <RequestId error={item.error} />
      </>
    );
  } else {
    body = <ItemFields key={item.data.id} heapRef={heapRef} item={item.data} entry={entry} list={list} />;
  }

  return (
    <>
      {/* On a phone the sheet covers the list, and a tap on what shows of it closes the sheet. */}
      <div aria-hidden="true" onClick={onClose} className="fixed inset-0 z-40 bg-black/40 sm:hidden" />
      {/* Full screen takes the pane out of the row beside the list; its slot stays, so the list keeps its width, its
          height and so its scroll position. */}
      {full && <div aria-hidden="true" className="hidden h-dvh w-[26rem] shrink-0 lg:block" />}
      <motion.section
        ref={paneRef}
        tabIndex={-1}
        aria-labelledby={headingId}
        data-item-pane=""
        {...drag.paneProps}
        // Escape leaves full screen and keeps the item open; the page's own Escape (closing the item) sees it handled.
        onKeyDown={(event) => {
          // ↑ ↓ walk the list while focus is on the pane itself or its top bar, not in a field or a button of the body.
          const target = event.target as HTMLElement;
          if (
            (event.key === "ArrowUp" || event.key === "ArrowDown") &&
            !event.metaKey &&
            !event.ctrlKey &&
            !event.altKey &&
            !event.shiftKey &&
            (target === event.currentTarget || target.closest("[data-pane-bar]"))
          ) {
            event.preventDefault();
            event.currentTarget
              .querySelector<HTMLElement>(`a[data-walk="${event.key === "ArrowUp" ? "previous" : "next"}"]`)
              ?.click();
            return;
          }
          if (full && event.key === "Escape" && !event.defaultPrevented && !document.querySelector("[role=dialog]")) {
            event.preventDefault();
            fullScreen.leave();
          }
        }}
        className={`fixed inset-x-0 bottom-(--keyboard-inset) z-40 scroll-pt-20 overflow-y-auto bg-surface text-ink shadow-2xl outline-none sm:top-0 sm:bottom-0 sm:z-20 sm:max-h-none sm:rounded-none sm:border-l sm:border-line lg:shadow-none ${
          full
            ? "top-0 max-h-none sm:left-20 sm:w-auto lg:left-[calc(max(0px,(100vw-92rem)/2)+15rem)] lg:overscroll-contain"
            : "max-h-[calc(88dvh-var(--keyboard-inset))] rounded-t-2xl sm:left-auto sm:w-[25rem] lg:sticky lg:right-auto lg:bottom-auto lg:h-dvh lg:w-[26rem] lg:shrink-0"
        }`}
      >
        {/* The top bar is what drags (the pane's scroll padding keeps what is scrolled to out from under it): down to close the phone's sheet, right to close the tablet's panel. */}
        <div
          {...drag.handleProps}
          data-pane-bar=""
          className="sticky top-0 z-10 flex items-center gap-2 bg-surface px-4 pt-3 pb-2 sm:px-5 sm:pt-5"
        >
          {drag.enabled && (
            <span
              aria-hidden="true"
              className="absolute top-1.5 left-1/2 h-1 w-10 -translate-x-1/2 rounded-full bg-line sm:hidden"
            />
          )}
          <h2 id={headingId} className="min-h-6 flex-1 text-xs font-medium text-muted">
            <span className="sr-only">Item</span>
            {entry && section && <span aria-hidden="true">{section}</span>}
          </h2>
          {/* On a phone the sheet closes and the next row is a tap away, so only the pane walks the list. */}
          {listed && (
            <div className="flex max-sm:hidden">
              {(["Previous item", "Next item"] as const).map((label) => (
                <WalkLink
                  key={label}
                  link={
                    walkLink ??
                    ((key) => ({
                      to: "/teams/$team/heaps/$heap/items/$item",
                      params: { ...heapRef, item: key },
                      search: true,
                    }))
                  }
                  itemKey={label === "Previous item" ? previousKey : nextKey}
                  label={label}
                  icon={label === "Previous item" ? ChevronUp : ChevronDown}
                  onWalk={() => (walkedBy.current = label)}
                />
              ))}
            </div>
          )}
          {/* Keyed, so walking to the next item doesn't carry the check over. */}
          <CopyKey key={itemKey} heapRef={heapRef} itemKey={itemKey} />
          <button
            type="button"
            onClick={full ? fullScreen.leave : fullScreen.enter}
            aria-label={full ? "Exit full screen" : "Full screen"}
            title={full ? "Exit full screen" : "Full screen"}
            className="flex size-9 items-center justify-center rounded-lg text-ink-soft hover:bg-sunken pointer-coarse:size-11 max-sm:hidden"
          >
            {full ? (
              <Minimize2 aria-hidden="true" className="size-4" />
            ) : (
              <Maximize2 aria-hidden="true" className="size-4" />
            )}
          </button>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close"
            aria-keyshortcuts="Escape"
            className="flex size-9 items-center justify-center rounded-lg text-ink-soft hover:bg-sunken pointer-coarse:size-11"
          >
            <X aria-hidden="true" className="size-4" />
          </button>
        </div>
        <div
          className={`px-4 pb-[max(env(safe-area-inset-bottom),1.5rem)] has-[[data-state-bar]]:pb-0 sm:px-5 ${full ? "mx-auto max-w-[720px]" : ""}`}
        >
          {body}
        </div>
      </motion.section>
    </>
  );
}

/**
 * The item's key in the header, as the button that copies the item's short link (ux.md, The item §8). The header stays
 * in view, so the icon turning into a check for two seconds confirms the copy, and a toast says only a failure.
 */
function CopyKey({ heapRef, itemKey }: { heapRef: HeapRef; itemKey: string }) {
  const { copied, copy } = useCopyText();
  const setToast = useToast();
  const Icon = copied ? Check : LinkIcon;
  return (
    <>
      <button
        type="button"
        title="Copy link"
        aria-label={`Copy link to ${itemKey}`}
        onClick={() =>
          void copy(shortLink(heapRef.team, heapRef.heap, itemKey)).then(
            (worked) => worked || setToast({ message: "Couldn't copy the link.", error: true }),
          )
        }
        className="flex h-9 items-center gap-1.5 rounded-lg px-2 font-mono text-xs text-ink-soft hover:bg-sunken pointer-coarse:h-11"
      >
        {itemKey}
        <Icon aria-hidden="true" className="size-3.5" />
      </button>
      <span role="status" className="sr-only">
        {copied ? "Link copied" : ""}
      </span>
    </>
  );
}

/**
 * A header button that opens the item above or below this one, in place of it. Disabled at either end of the list,
 * and still focusable there, so focus that walked to the end stays put and a screen reader still finds it.
 */
function WalkLink({
  link,
  itemKey,
  label,
  icon: Icon,
  onWalk,
}: {
  link: (key: string) => LinkProps;
  itemKey: string | undefined;
  label: string;
  icon: typeof ChevronUp;
  onWalk: () => void;
}) {
  const className =
    "flex size-9 items-center justify-center rounded-lg text-ink-soft hover:bg-sunken aria-disabled:opacity-40 aria-disabled:hover:bg-transparent";
  if (itemKey === undefined) {
    return (
      <span role="link" tabIndex={0} aria-disabled="true" aria-label={label} className={className}>
        <Icon aria-hidden="true" className="size-4" />
      </span>
    );
  }
  return (
    <Link
      {...link(itemKey)}
      // In place of this item, so Back still closes the pane rather than walking back up the list.
      replace
      state={(prev) => prev}
      // The list beside or under the pane keeps its place.
      resetScroll={false}
      aria-label={label}
      data-walk={label === "Previous item" ? "previous" : "next"}
      onClick={onWalk}
      className={className}
    >
      <Icon aria-hidden="true" className="size-4" />
    </Link>
  );
}

/** Whether the open item is shown full screen: `full=1` in the address (ux.md, The item §23). */
export function useFullScreenShown() {
  return useRouterState({ select: (state) => (state.location.search as { full?: unknown }).full === 1 });
}

/**
 * Whether an item opened from a list opens full screen: the person's "Open items" setting says so, and the screen isn't
 * a phone, where an item is always a sheet (ux.md, The item §23). Nothing is built until `me` has loaded.
 */
export function useOpensFullScreen() {
  const { data: me } = useMe();
  const phone = useMedia(PHONE);
  return me?.item_opening === "full_screen" && !phone;
}

/**
 * Whether the open item is full screen, which the location's `full=1` says, and the way in and out of it (ux.md, The
 * item). Going in is a history entry of its own, marked `fullBack`, so leaving by Escape or ⤡ goes back to the pane;
 * an item reached by a full link or a reload has no such entry, so leaving replaces it with the pane's address. The
 * pane stays mounted through both, so an unsaved draft in it survives.
 */
function useFullScreen() {
  const router = useRouter();
  const navigate = useNavigate();
  const full = useFullScreenShown();
  const fullBack = useRouterState({ select: (state) => state.location.state.fullBack === true });
  // A second Escape or ⤡ while the first one's Back is under way would go back past the pane.
  const leaving = useRef(false);
  return {
    full,
    enter: () =>
      void navigate({
        to: ".",
        search: (prev: object) => ({ ...prev, full: 1 as const }),
        state: (prev) => ({ ...prev, fullBack: true }),
        resetScroll: false,
      }),
    leave: () => {
      const pane = {
        to: ".",
        search: (prev: object) => ({ ...prev, full: undefined }),
        state: (prev: HistoryState) => prev,
        replace: true,
        resetScroll: false,
      } as const;
      if (!fullBack) {
        void navigate(pane);
        return;
      }
      if (leaving.current) return;
      leaving.current = true;
      // ↑ ↓ in full screen replace its entry, so the pane one entry back may be another item's. Back lands there,
      // and then the entry becomes this item's pane, as if the walk had been in the pane.
      const here = router.buildLocation(pane).href;
      const unsubscribe = router.subscribe("onResolved", () => {
        unsubscribe();
        leaving.current = false;
        // By its address: `.` would now be the item Back landed on.
        if (router.state.location.href !== here) {
          void navigate({ href: here, state: pane.state, replace: true, resetScroll: false });
        }
      });
      router.history.back();
    },
  };
}

/**
 * Closing by drag, with a finger: the phone's sheet comes up from the bottom and drags down, the tablet's panel drags
 * right. Only the top bar starts a drag, so the fields scroll as usual. On a wide screen the pane stays put.
 */
function useDragToClose(onClose: () => void) {
  const phone = useMedia(PHONE);
  const tablet = useMedia(TABLET);
  const touch = useMedia(TOUCH);
  const controls = useDragControls();
  const axis = phone ? "y" : tablet && touch ? "x" : null;

  const onDragEnd = (_event: unknown, info: PanInfo) => {
    const distance = axis === "y" ? info.offset.y : info.offset.x;
    const speed = axis === "y" ? info.velocity.y : info.velocity.x;
    if (distance > CLOSE_DISTANCE || speed > CLOSE_SPEED) onClose();
  };

  if (axis === null) return { enabled: false, paneProps: {}, handleProps: {} };
  return {
    enabled: true,
    paneProps: {
      drag: axis,
      dragControls: controls,
      dragListener: false,
      dragConstraints: { top: 0, bottom: 0, left: 0, right: 0 },
      dragElastic: axis === "y" ? { top: 0, bottom: 1 } : { left: 0, right: 1 },
      dragSnapToOrigin: true,
      onDragEnd,
      ...(phone && {
        initial: { y: "100%" },
        animate: { y: 0 },
        transition: { type: "spring" as const, bounce: 0, duration: 0.3 },
      }),
    },
    handleProps: {
      onPointerDown: (event: React.PointerEvent) => controls.start(event),
      style: { touchAction: "none" },
    },
  } as const;
}

/**
 * The item as it reads (ux.md, The item): the title with its main state button and ⋯, the status line, what waits
 * for the person, the fields, the context, the steps, the questions and the history. Each change saves on its own, with
 * the item's version in `If-Match`.
 */
function ItemFields({
  heapRef,
  item,
  entry,
  list,
}: {
  heapRef: HeapRef;
  item: Item;
  entry: RankedItem | undefined;
  list: Pick<RankedList, "ranked" | "as_of"> | undefined;
}) {
  const phone = useMedia(PHONE);
  const update = useUpdateItem(heapRef);
  const savingTitle = useSavingFields(heapRef, item.key).has("title");
  const waits = useItemWaits(item);
  const focusAfterRender = useFocusAfterRender();

  const closed = isClosed(item.state);
  const canEdit = item.allowed_actions.includes("edit") && !closed;
  const canReopen = item.allowed_actions.includes("reopen");
  const save = (patch: ItemPatchRequest) => update.mutate({ item, patch });
  // A change to a state that takes the item back from the agent that has it asks first (ux.md, The item); the server
  // does the take back with the change.
  const [askState, setAskState] = useState<ItemState | null>(null);
  const asker = useRef<HTMLElement | null>(null);
  // The context form's way to save its draft, while one is open. A change that closes the item goes after it, so text
  // typed for the close isn't lost to the item turning read-only.
  const [flushDraft, setFlushDraft] = useState<FlushDraft | null>(null);
  const changeState = (state: ItemState) => {
    if (state === item.state) return;
    if (flushDraft !== null && isClosed(state)) {
      void flushDraft().then((saved) => saved && changeStateNow(state));
    } else {
      changeStateNow(state);
    }
  };
  const changeStateNow = (state: ItemState) => {
    if (takesBack(item, state)) {
      asker.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      setAskState(state);
    } else {
      save({ state });
    }
  };
  const cancelAsking = () => {
    setAskState(null);
    focusAfterRender(() => asker.current);
  };
  const confirmAsking = askState !== null && (
    <TakeBackAndChange
      state={askState}
      phone={phone}
      title={item.title}
      pending={update.isPending}
      onConfirm={() => {
        save({ state: askState });
        setAskState(null);
      }}
      onCancel={cancelAsking}
    />
  );
  // Once the agent chip is gone with its turn, focus goes to the ⋯ that is left.
  const focusMore = () =>
    focusAfterRender(() => document.querySelector<HTMLElement>("[data-item-pane] button[aria-label='More']"));

  const saveTitle = (text: string) => {
    if (text.trim() !== "" && text !== item.title) save({ title: text });
  };
  // Awaitable, and apart from `update`, so the context form says its own failure and the pane doesn't say it twice.
  const saveDescription = useUpdateItem(heapRef);
  const saveContext = async (text: string) => {
    const description = text.trim() === "" ? null : text;
    if (description !== (item.description ?? null)) await saveDescription.mutateAsync({ item, patch: { description } });
  };

  // Split's dialog lives here, not in ItemActions, which is a different instance on each side of the phone width: a
  // draft in it survives a resize or a rotation. Closing gives focus to ⋯, or to the main button once ⋯ is gone.
  const [splitting, setSplitting] = useState(false);
  // What was typed in Why it's blocked, kept here for the same reason; null while nothing is.
  const [reasonDraft, setReasonDraft] = useState<string | null>(null);
  const moreRef = useRef<HTMLButtonElement>(null);
  const mainRef = useRef<HTMLButtonElement>(null);
  const closeSplit = () => {
    setSplitting(false);
    focusAfterRender(() => moreRef.current ?? mainRef.current);
  };
  const doneSplit = () => {
    setSplitting(false);
    focusAfterRender(() => mainRef.current);
  };
  const actions = (variant: "inline" | "bar") => (
    <ItemActions
      heapRef={heapRef}
      item={item}
      variant={variant}
      save={save}
      onState={changeState}
      onSplit={() => setSplitting(true)}
      reasonDraft={reasonDraft}
      onReasonDraft={setReasonDraft}
      moreRef={moreRef}
      mainRef={mainRef}
    />
  );

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-1.5">
        <div className="flex items-start gap-2">
          {/* Keyed by the saved text, so a save from elsewhere shows up here, and by whether it can be edited, so text a
            refused save left behind goes once the item turns read-only (held by someone else's agent meanwhile).
            Labelled by attribute, as a wrapping label would take the text typed in as part of its own. */}
          <textarea
            aria-label="Title"
            key={`${canEdit}:${item.title}`}
            defaultValue={item.title}
            disabled={!canEdit}
            rows={1}
            onBlur={(e) => saveTitle(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                e.currentTarget.blur();
              } else if (e.key === "Escape") {
                // Undoes the typing, and keeps the item open.
                e.preventDefault();
                e.currentTarget.value = item.title;
                e.currentTarget.blur();
              }
            }}
            className="field-sizing-content -mx-1.5 min-w-0 flex-1 resize-none rounded-lg bg-transparent px-1.5 py-0.5 text-lg leading-snug font-semibold outline-none enabled:hover:bg-sunken disabled:opacity-100"
          />
          <Saving pending={savingTitle} className="mt-2" />
          {!phone && actions("inline")}
        </div>
        {!phone && confirmAsking}
        <StatusLine
          heapRef={heapRef}
          item={item}
          entry={entry}
          list={list}
          canReopen={canReopen}
          onTakenBack={focusMore}
        />
      </div>

      <HeldBanner heapRef={heapRef} item={item} onTakenBack={focusMore} />

      <WaitsForYou heapRef={heapRef} item={item} waits={waits} />

      <ItemFieldList heapRef={heapRef} item={item} entry={entry} canEdit={canEdit} save={save} />
      {update.error && (
        <>
          <p role="alert" className="text-sm text-overdue-ink">
            {itemProblem(update.error)}
          </p>
          <RequestId error={update.error} />
        </>
      )}

      <ContextDraft.Provider value={setFlushDraft}>
        <ItemContext item={item} canEdit={canEdit} onSave={saveContext} />
      </ContextDraft.Provider>

      <ItemDocuments heapRef={heapRef} item={item} />

      <ItemComments heapRef={heapRef} item={item} />

      <ItemSteps heapRef={heapRef} item={item} />

      <ItemFrom item={item} />
      <ItemBecame item={item} />

      <ItemQuestions heapRef={heapRef} item={item} waits={waits} />

      <ItemRuns item={item} />

      {/* History starts collapsed and loads once opened; each item opens with it collapsed again. Who added the
          item stays in view, on the same line as History's toggle. */}
      <section aria-label="History" className="relative border-t border-line pt-3">
        <HistoryDisclosure scope={{ heap: heapRef }} entityId={item.id} className="" section />
        <div className="absolute top-3 right-0 flex h-9 items-center pointer-coarse:h-11">
          <AddedBy item={item} />
        </div>
      </section>

      {phone && actions("bar")}
      {phone && confirmAsking}
      <SplitNoteDialog heapRef={heapRef} item={item} isOpen={splitting} onClose={closeSplit} onDone={doneSplit} />
    </div>
  );
}

/**
 * Asks before a state change takes the item back from the agent that has it: inline under the title on a wide
 * screen and a tablet, a sheet on a phone.
 */
function TakeBackAndChange({
  state,
  phone,
  title,
  pending,
  onConfirm,
  onCancel,
}: {
  state: ItemState;
  phone: boolean;
  title: string;
  pending: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const questionId = useId();
  const verb = state === "in_progress" ? "start" : "close";
  const question = `An agent has this. ${gerund(state)} it takes it back. Take it back and ${verb} it?`;
  const confirmLabel = `Take back and ${verb}`;
  if (!phone) {
    return (
      <InlineConfirm
        question={question}
        confirmLabel={confirmLabel}
        pending={pending}
        error={null}
        onConfirm={onConfirm}
        onCancel={onCancel}
      />
    );
  }
  return (
    <Sheet
      title="Take back from the agent?"
      role="alertdialog"
      describedBy={questionId}
      isOpen
      onClose={onCancel}
      aside={title}
    >
      <div className="flex flex-col gap-2 pb-1">
        <p id={questionId} className="px-1 py-1 text-[15px] text-ink">
          {question}
        </p>
        <button
          type="button"
          autoFocus
          disabled={pending}
          aria-busy={pending || undefined}
          onClick={onConfirm}
          className="flex min-h-13 items-center justify-center gap-2 rounded-xl bg-accent text-[15px] font-semibold text-stone-950 disabled:not-aria-busy:opacity-40"
        >
          <Saving pending={pending} />
          {confirmLabel}
        </button>
        <button
          type="button"
          onClick={onCancel}
          className="min-h-13 rounded-xl border border-line text-[15px] text-ink"
        >
          Cancel
        </button>
      </div>
    </Sheet>
  );
}

/**
 * Who added the item and how long ago, as the server labels it: "Added by Sam 4 days ago", or "by you" for the
 * viewer's own, as History says "You".
 */
function AddedBy({ item }: { item: Item }) {
  const by = useUserName(item.created_by);
  return (
    <p className="text-xs text-muted">
      Added{by && ` by ${by}`} <time dateTime={new Date(item.created_at).toISOString()}>{item.created_label}</time>
    </p>
  );
}

/**
 * Where the item came from: `From: "Rotate the certs", a note`, linking to that item, and
 * " · added by an agent" when a run added it. An item whose origin the viewer can't see shows "Added by an agent"
 * alone. Nothing when it has neither.
 */
function ItemFrom({ item }: { item: Item }) {
  const { origin, added_in_run: addedInRun } = item;
  const overList = useOverListLink();
  if (!origin && !addedInRun) return null;
  if (!origin) return <p className="text-sm text-ink-soft">Added by an agent</p>;
  return (
    <p className="text-sm text-ink-soft">
      From:{" "}
      <Link
        to="/teams/$team/heaps/$heap/items/$item"
        params={{ team: origin.heap.team_slug, heap: origin.heap.slug, item: origin.key }}
        {...overList({ team: origin.heap.team_slug, heap: origin.heap.slug }, origin.key)}
        className="text-accent-ink underline"
      >
        “{origin.title}”, a {origin.kind}
      </Link>
      {addedInRun && " · added by an agent"}
    </p>
  );
}
