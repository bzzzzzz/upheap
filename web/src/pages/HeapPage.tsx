import { Link, type LinkProps, type NavigateOptions } from "@tanstack/react-router";
import { ChevronRight, Layers } from "lucide-react";
import { AnimatePresence } from "motion/react";
import { Fragment, useEffect, useMemo, useState, type ComponentProps, type ReactNode } from "react";

import { ApiProblem, isNotFound, requestIdOf, type HeapRef } from "../api/client";
import type { HeapSummary, Item, ItemPatchRequest, RankedItem, RankedList } from "../api/schema";
import { useUpdateItem } from "../api/queries/items";
import { useRankedList } from "../api/queries/lists";
import { isPrioritySort } from "../api/queries/placing";
import { useMe } from "../api/queries/me";
import { rowClass } from "../components/HeapSwitcher";
import { useConfirmAgentStateChange } from "../components/agentConfirm";
import { AddItem } from "../components/AddItem";
import { compactButtonClass } from "../components/buttons";
import { HeapContextLink } from "../components/HeapContextLink";
import {
  ComingRow,
  focusFirstRow,
  ItemRow,
  useRefocusStartedRow,
  type ChangeState,
  type RowFilters,
} from "../components/ItemRow";
import { STATE_LABELS } from "../components/labels";
import { ItemPane, useFullScreenShown, useOpensFullScreen } from "../components/ItemPane";
import { useListSearch } from "../components/listSearch";
import { itemProblem } from "../components/itemProblems";
import { FilterChips, ListControls, type Panel } from "../components/ListControls";
import { usePlaceRows } from "../components/placeRows";
import { SelectionBars } from "../components/SelectionBar";
import { titleTeam } from "../components/teamName";
import { useToast } from "../components/UndoToast";
import { useCloseItem } from "../components/useCloseItem";
import { SelectButton, useSelectMode } from "../components/useSelectMode";
import {
  DEFAULT_MODES,
  filterCount,
  itemAddress,
  listQueryFor,
  matchesSearch,
  parseItemAddress,
  pinnedTitle,
  placeOf,
  SHOWN_STATES,
  splitList,
  toggled,
  viewChanges,
  type ListSearch,
} from "../components/listView";
import { Kbd, MAC } from "../components/Kbd";
import { HeapNotFound } from "../components/NotFound";
import { RequestId } from "../components/RequestId";

/**
 * The main view: what to work on, highest priority first. The server applies the view (`view`, from the URL); the
 * page only narrows it further by the search text.
 * `itemKey` is the key of the item open over the list, if any (ux.md, The item), and `itemHeap` the slug of the heap
 * under this one that it is in, when it isn't this heap's own.
 */
export function HeapPage({
  heap: heapRef,
  itemKey,
  itemHeap,
  view,
  onViewChange,
}: {
  heap: HeapRef;
  itemKey: string | undefined;
  itemHeap: string | undefined;
  view: ListSearch;
  onViewChange: (view: ListSearch) => void;
}) {
  const { search, setSearch } = useListSearch();
  // While text is searched for, the reminders to come are asked for too, so the search finds them.
  const list = useRankedList(heapRef, listQueryFor(view, search));
  const [panel, setPanel] = useState<Panel>(null);
  const changeState = useChangeState(heapRef, list.data);
  // A change to an item an agent has asks first: every way of changing a state in the list goes through it.
  const agentConfirm = useConfirmAgentStateChange(changeState.run);
  const listPage = useMemo<NavigateOptions>(
    // Without full screen (ux.md, The item §23), which would carry on to the next item opened from the list.
    () => ({
      to: "/teams/$team/heaps/$heap",
      params: heapRef,
      search: (prev) => ({ ...prev, full: undefined, in: undefined }),
    }),
    [heapRef],
  );
  const closeItem = useCloseItem(listPage, itemKey);
  const full = useFullScreenShown() && itemKey !== undefined;
  useRefocusStartedRow(list.data);

  // Select mode (ux.md, The list §19): the location's state says it is on, the selected items are kept here, and the
  // rows it can select are the ones of the list's sections that are shown.
  const { selecting, leave: leaveSelecting } = useSelectMode(heapRef);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  // The last row toggled, where a Shift-click's range starts.
  const [anchor, setAnchor] = useState<string | null>(null);
  const selectable = useMemo(
    () => (list.data ? everyEntry(shownSections(list.data, search)).map((entry) => entry.item) : []),
    [list.data, search],
  );
  const selectableIds = selectable.map((item) => item.id).join(",");
  // Adjusted as the page renders, not in an effect, so a render never shows what has been dropped. The selection ends
  // with select mode, and only what the list shows stays selected: an item a filter or the search hides doesn't come
  // back with it.
  const [seen, setSeen] = useState({ selecting, selectableIds });
  if (seen.selecting !== selecting || seen.selectableIds !== selectableIds) {
    setSeen({ selecting, selectableIds });
    const shown = new Set(selectableIds.split(","));
    const kept = selecting ? [...selected].filter((id) => shown.has(id)) : [];
    if (kept.length !== selected.size) setSelected(new Set(kept));
    if (!selecting && anchor !== null) setAnchor(null);
  }
  const toggle = (id: string, range: boolean) => {
    const from = anchor === null ? -1 : selectable.findIndex((item) => item.id === anchor);
    const to = selectable.findIndex((item) => item.id === id);
    const next = new Set(selected);
    if (range && from >= 0) {
      for (const item of selectable.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(item.id);
    } else if (!next.delete(id)) {
      next.add(id);
    }
    setSelected(next);
    setAnchor(id);
  };

  // The list's keys (ux.md, The list §4): the arrows start on the first row when nothing has the focus, and
  // Escape closes the open item, or leaves select mode. The rows handle the arrows, `x` and `s` themselves.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === "ArrowDown" && document.activeElement === document.body) {
        event.preventDefault();
        focusFirstRow();
      } else if (event.key === "Escape" && selecting && !document.querySelector("[role=dialog]")) {
        event.preventDefault();
        leaveSelecting();
      } else if (event.key === "Escape" && closeItem && !document.querySelector("[role=dialog]")) {
        event.preventDefault();
        closeItem();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [closeItem, selecting, leaveSelecting]);

  // The heap of the open item: this one's, or the heap under it that `in` names, which a stale `in` doesn't find.
  const openHeapId =
    itemHeap === undefined
      ? list.data?.heap.id
      : (list.data?.child_heaps.find((child) => child.slug === itemHeap)?.id ?? "");
  const paneHeap = itemHeap === undefined ? heapRef : { team: heapRef.team, heap: itemHeap };
  const place = itemKey && list.data ? placeOf(list.data, itemKey, openHeapId) : undefined;
  // The rows on screen, top to bottom, the reminders to come last, for the pane's ↑ ↓.
  const onScreen = list.data ? rowsOnScreen(shownSections(list.data, search)) : [];
  const index = onScreen.findIndex((item) => item.key === itemKey && item.heap_id === openHeapId);
  // With the items of heaps under this one in the list, keys alone don't say which item is next: addresses do.
  const merged = (list.data?.child_heaps.length ?? 0) > 0;
  const walkKey = (item: Item | undefined) => {
    const slug = list.data?.child_heaps.find((child) => child.id === item?.heap_id)?.slug ?? heapRef.heap;
    return item && (merged ? itemAddress({ team: heapRef.team, heap: slug }, item.key) : item.key);
  };
  const walkLink = (address: string): LinkProps => {
    const at = parseItemAddress(address);
    return {
      to: "/teams/$team/heaps/$heap/items/$item",
      params: { ...heapRef, item: at?.key ?? "" },
      search: (prev: object) => ({ ...prev, in: at && at.heap !== heapRef.heap ? at.heap : undefined }),
    };
  };
  // A link to an item in a missing heap shows only the heap's not-found page.
  const pane = itemKey && closeItem && !(list.isError && isNotFound(list.error)) && (
    <ItemPane
      heapRef={paneHeap}
      itemKey={itemKey}
      entry={place?.entry}
      section={place?.section}
      listed={index >= 0}
      previousKey={index > 0 ? walkKey(onScreen[index - 1]) : undefined}
      nextKey={index >= 0 ? walkKey(onScreen[index + 1]) : undefined}
      walkLink={merged ? walkLink : undefined}
      listName={list.data?.heap.name}
      list={
        isPrioritySort(view.sort) && !merged && search.trim() === "" && !list.isPlaceholderData ? list.data : undefined
      }
      onClose={closeItem}
    />
  );

  return (
    // On a wide screen the item pane sits beside the list; narrower, it's fixed over it.
    // With a mouse, the list's column fills the height left in the window, so its hint bar ends at the window's bottom.
    <div className="lg:flex lg:items-start lg:pointer-fine:flex-1">
      {/* Under a full-screen item the list stays, keeping its place, but out of reach of the keyboard. */}
      <div
        inert={full}
        className="min-w-0 flex-1 lg:has-[~[data-item-pane]]:pr-6 lg:pointer-fine:flex lg:pointer-fine:flex-col lg:pointer-fine:self-stretch"
      >
        <ListPage
          heapRef={heapRef}
          itemKey={itemKey}
          itemHeap={itemHeap}
          list={list}
          view={view}
          onViewChange={onViewChange}
          search={search}
          onSearch={setSearch}
          panel={panel}
          onPanel={setPanel}
          onChangeState={agentConfirm.onChangeState}
          select={
            selecting
              ? { items: selectable, selected, onToggle: toggle, onSelect: setSelected, onDone: leaveSelecting }
              : undefined
          }
        />
      </div>
      {pane}
      {agentConfirm.confirm}
    </div>
  );
}

/**
 * Changes an item's state from the list, by a row's buttons, `x`, `s` or a swipe, then offers to undo it
 * (ux.md, The list §3). Undo puts back the state it had, and the blocker and the reason with it. After Done, when
 * nothing else is in progress, the toast also offers to start the top open item (ux.md, The list §10).
 */
export function useChangeState(heapRef: HeapRef, list: RankedList | undefined) {
  const update = useUpdateItem(heapRef);
  const setToast = useToast();
  const failed = (error: Error) =>
    setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });

  const run: ChangeState = (item, state, onError) => {
    const next = state === "done" && list ? nextToStart(list, item) : undefined;
    // `mutateAsync`, not `mutate` with callbacks: the toast can outlive the list (it stays while in the heap), and
    // TanStack drops a call's callbacks once the component that made it has unmounted.
    update.mutateAsync({ item, patch: { state } }).then(
      (saved) => {
        const restore: ItemPatchRequest = { state: item.state };
        if (item.state === "blocked" && item.blocked_by) restore.blocked_by_item_id = item.blocked_by.id;
        if (item.state === "blocked" && item.blocked_reason) restore.blocked_reason = item.blocked_reason;
        setToast({
          message: `“${item.title}” is ${STATE_LABELS[state].toLowerCase()}.`,
          undo: () => update.mutateAsync({ item: saved, patch: restore }).then(undefined, failed),
          action: next && { label: `Start next: ${next.title}`, run: () => run(next, "in_progress") },
        });
      },
      (error: Error) => {
        failed(error);
        onError?.();
      },
    );
  };
  return { run };
}

/**
 * The item to offer starting once `done` is done: the top open item, but only when no other item in the heap is in
 * progress, including any the view or its filters leave out. If one is, the user is carrying on with it, and the
 * offer would be noise.
 */
function nextToStart(list: RankedList, done: Item) {
  const othersInProgress = list.in_progress_count - (done.state === "in_progress" ? 1 : 0);
  if (othersInProgress > 0) return undefined;
  // The heap's own items only: a heap under it has its own list, and the change runs in this heap.
  return everyEntry(list).find(
    (entry) => entry.item.id !== done.id && entry.item.state === "open" && entry.item.heap_id === list.heap.id,
  )?.item;
}

/** Select mode as the list uses it (ux.md, The list §19). */
type SelectState = {
  items: Item[];
  selected: ReadonlySet<string>;
  onToggle: (id: string, range: boolean) => void;
  onSelect: (ids: Set<string>) => void;
  onDone: () => void;
};

/** The list itself, with its controls. */
function ListPage({
  heapRef,
  itemKey,
  itemHeap,
  list,
  view,
  onViewChange,
  search,
  onSearch,
  panel,
  onPanel,
  onChangeState,
  select,
}: {
  heapRef: HeapRef;
  itemKey: string | undefined;
  itemHeap: string | undefined;
  list: ReturnType<typeof useRankedList>;
  view: ListSearch;
  onViewChange: (view: ListSearch) => void;
  search: string;
  onSearch: (search: string) => void;
  panel: Panel;
  onPanel: (panel: Panel) => void;
  onChangeState: ChangeState;
  /** Set in select mode: the rows that can be selected, those that are, and what the bars and rows do about it. */
  select: SelectState | undefined;
}) {
  const { data: me } = useMe();
  const opensFull = useOpensFullScreen();
  const team = titleTeam(me, heapRef);
  const filters = filterCount(view);
  const changed = filters > 0 || viewChanges(view).length > 0;
  // The Show section offers the heaps under this one only where there are some, as the Heaps group does.
  const teamHeaps = me?.teams.find((t) => t.slug === heapRef.team)?.heaps;
  const self = teamHeaps?.find((heap) => heap.slug === heapRef.heap);
  const hasChildren = self !== undefined && directChildren(teamHeaps, self.id).length > 0;
  if (list.isPending) {
    return <p className="py-16 text-center text-muted">Loading…</p>;
  }

  const controls = (
    <ListControls
      heapRef={heapRef}
      view={view}
      onChange={onViewChange}
      search={search}
      onSearch={onSearch}
      panel={panel}
      onPanel={onPanel}
      extra={<SelectButton heapRef={heapRef} />}
      hasChildren={hasChildren}
      // None while the previous view stands in for this one, so the panel never shows its counts as this view's.
      counts={
        list.data && !list.isPlaceholderData
          ? { listed: everyEntry(list.data).length, total: list.data.unfiltered_count }
          : undefined
      }
    />
  );

  if (list.isError) {
    if (isNotFound(list.error)) return <HeapNotFound />;
    // A view the server refuses (a stale tag in a bookmark, say) keeps the controls, so it can be changed or reset.
    const badView = list.error instanceof ApiProblem && (list.error.status === 400 || list.error.status === 422);
    return (
      <main>
        {badView && controls}
        <div className="py-16 text-center">
          <p role="alert" className="text-red-700 dark:text-red-400">
            {badView ? `This view can't be shown: ${list.error.message}` : list.error.message}
          </p>
          <RequestId error={list.error} className="justify-center" />
          {badView && (
            <button
              type="button"
              onClick={() => onViewChange({})}
              className="mt-4 text-sm text-stone-500 underline hover:text-stone-900 dark:hover:text-stone-100"
            >
              Reset to the default view
            </button>
          )}
        </div>
      </main>
    );
  }

  const { heap, hidden_count, unfiltered_count } = list.data;
  const childHeaps = new Map(list.data.child_heaps.map((child) => [child.id, child]));
  const { pinned, ranked, blocked, coming } = shownSections(list.data, search);
  const listed = everyEntry(list.data).length;
  const shown = pinned.length + ranked.length + blocked.length + coming.length;
  const narrowed = search.trim() !== "" || filters > 0;
  // The ranked group can be placed by hand (ux.md, The list) only in the priority sort, without the items of heaps
  // under it, with nothing searched for and no selecting, by someone who can edit items. A held item offers its reader
  // only taking it back, and can still be placed, so some entry offering `edit` or `take_back` says they can.
  const placing =
    isPrioritySort(view.sort) &&
    list.data.child_heaps.length === 0 &&
    search.trim() === "" &&
    !select &&
    !list.isPlaceholderData &&
    ranked.length > 1 &&
    ranked.some(({ item }) => item.allowed_actions.some((action) => action === "edit" || action === "take_back"));
  // The keys the hint bar shows for what's on screen (ux.md, Keyboard).
  const canChange = [...pinned, ...ranked, ...blocked].some((entry) =>
    entry.item.allowed_actions.includes("change_state"),
  );
  const hints: { keys: string; label: string }[] = select
    ? [
        { keys: "⇧ ↑ ↓", label: "Select" },
        { keys: "Esc", label: "Done selecting" },
      ]
    : itemKey !== undefined
      ? [
          { keys: "↑ ↓", label: "Walk" },
          { keys: "Esc", label: "Close" },
          ...(heap.archived ? [] : [{ keys: "N", label: "Add" }]),
          { keys: "/", label: "Search" },
        ]
      : [
          { keys: "↑ ↓", label: "Move" },
          { keys: "↵", label: "Open" },
          ...(placing ? [{ keys: MAC ? "⌥↑↓" : "Alt ↑↓", label: "Move" }] : []),
          ...(canChange
            ? [
                { keys: "S", label: "Start" },
                { keys: "B", label: "Block" },
                { keys: "X", label: "Done" },
              ]
            : []),
          ...(heap.archived ? [] : [{ keys: "N", label: "Add" }]),
          { keys: "/", label: "Search" },
        ];
  // A tag or parameter chip in a row joins the view's filter, or leaves it when it is in it already.
  const rowFilters: RowFilters = {
    tags: new Set(splitList(view.tag)),
    options: new Set(splitList(view.param)),
    toggleTag: (tagId) => onViewChange({ ...view, tag: toggled(view.tag, tagId) }),
    toggleOption: (optionId) => onViewChange({ ...view, param: toggled(view.param, optionId) }),
  };
  const listProps = (entries: RankedItem[], pinned?: boolean) => ({
    entries,
    filters: rowFilters,
    heapRef,
    itemKey,
    itemHeap,
    childHeaps,
    onChangeState,
    compact: (entry: RankedItem) => pinned === true && entry.item.state === "in_progress",
    select,
  });
  const rows = (entries: RankedItem[], pinned?: boolean) => <ItemList {...listProps(entries, pinned)} />;

  return (
    // On a wide screen with a mouse, the hint bar sits at the end of a column at least the window's height, so it
    // stays at the window's bottom for a short heap as for a long one (ux.md, Keyboard).
    <main className="lg:pointer-fine:flex lg:pointer-fine:flex-1 lg:pointer-fine:flex-col">
      {/* Room under the list, so the last row clears the hint bar and a toast over it. */}
      <div className="lg:pointer-fine:pb-12">
        <div className="flex items-center justify-between gap-4 sm:mt-6 sm:mb-4">
          <div className="flex min-w-0 items-center gap-1">
            {/* On a phone the heap name is already at the top, as the heap switcher, with the context link beside it. */}
            <h1 className="min-w-0 truncate text-xl font-semibold tracking-tight max-sm:sr-only">
              {heap.name}
              {team && <span className="font-normal text-muted"> · {team}</span>}
            </h1>
            <HeapContextLink heapRef={heapRef} className={`${compactButtonClass.icon} max-sm:hidden`} />
          </div>
          <AddItem heapRef={heapRef} view={view} search={search} disabled={heap.archived} />
        </div>

        {select ? (
          <>
            {/* The wide bar takes the toolbar's place; a phone keeps the toolbar under its own bars. */}
            <div className="sm:hidden">{controls}</div>
            <SelectionBars
              heapRef={heapRef}
              childHeaps={childHeaps}
              items={select.items}
              selected={select.selected}
              onSelect={select.onSelect}
              onDone={select.onDone}
            />
          </>
        ) : (
          controls
        )}

        {changed && (
          <FilterChips
            heapRef={heapRef}
            view={view}
            onChange={onViewChange}
            // What the filters leave, before the search narrows it further, so both counts mean the same thing.
            shown={listed}
            // Not while the previous view stands in for this one, so a count from it never shows ("5 of 3").
            total={list.isPlaceholderData ? undefined : unfiltered_count}
          />
        )}

        {search.trim() !== "" && (
          <p role="status" className="sr-only">
            {shown === 1 ? "1 item matches" : `${shown} items match`}
          </p>
        )}

        {/* While another view loads, the previous one stays on screen, dimmed. */}
        <div aria-busy={list.isPlaceholderData} className={list.isPlaceholderData ? "opacity-60" : undefined}>
          <HeapsUnder heapId={heap.id} team={heapRef.team} />

          {shown === 0 && (
            <p className="py-12 text-center text-stone-500">
              {listed === 0 && hidden_count === 0 && !narrowed
                ? "Nothing here yet. Add the first thing on your plate."
                : "No items match."}
            </p>
          )}

          {pinned.length > 0 && <Section title={pinnedTitle(pinned)}>{rows(pinned, true)}</Section>}

          {ranked.length > 0 && (
            <Section title={pinned.length > 0 ? "Up next" : undefined}>
              <RankedRows {...listProps(ranked)} list={list.data} placing={placing} />
            </Section>
          )}

          {blocked.length > 0 && <Section title="Blocked">{rows(blocked)}</Section>}

          {coming.length > 0 && (
            <Section title="Reminders to come">
              <ol className="flex flex-col">
                {coming.map((item) => (
                  <ComingRow
                    key={item.id}
                    item={item}
                    heapRef={heapRef}
                    selected={item.key === itemKey && childHeaps.get(item.heap_id)?.slug === itemHeap}
                    itemOpen={itemKey !== undefined}
                    filters={rowFilters}
                    {...childRowProps(heapRef, childHeaps.get(item.heap_id), item.key, opensFull)}
                  />
                ))}
              </ol>
            </Section>
          )}
        </div>

        {hidden_count > 0 && <HiddenNote count={hidden_count} view={view} onViewChange={onViewChange} />}
      </div>

      <section
        aria-label="Keys on this screen"
        data-hint-bar=""
        className="sticky bottom-0 mt-auto hidden flex-wrap items-center gap-x-4 gap-y-1 border-t border-line bg-canvas/95 py-2 text-xs text-muted lg:pointer-fine:flex"
      >
        {hints.map(({ keys, label }) => (
          <span key={keys} className="flex items-center gap-1.5">
            <Kbd>{keys}</Kbd>
            {label}
          </span>
        ))}
        <span className="flex items-center gap-1.5">
          <Kbd>?</Kbd>
          All keys
        </span>
      </section>
    </main>
  );
}

/**
 * The list's groups, narrowed by the search text. `coming` is the reminders to come the server sent: all of them when
 * the view shows them, the ones searched for otherwise.
 */
function shownSections(list: RankedList, search: string) {
  const matching = (group: RankedItem[]) => group.filter((entry) => matchesSearch(entry, search));
  return {
    pinned: matching(list.pinned),
    ranked: matching(list.ranked),
    blocked: matching(list.blocked),
    coming: list.reminders.filter((item) => matchesSearch({ item }, search)),
  };
}

/** The items of the sections shown, in the order the rows are on screen. */
const rowsOnScreen = (sections: ReturnType<typeof shownSections>) => [
  ...everyEntry(sections).map((entry) => entry.item),
  ...sections.coming,
];

const everyEntry = (list: Pick<RankedList, "pinned" | "ranked" | "blocked">) => [
  ...list.pinned,
  ...list.ranked,
  ...list.blocked,
];

/**
 * How many items the view hides by their state, with the fix (ux.md, The list §12): Show them puts every
 * hidden state back in the list, at its default (In progress pinned, Open shown), or shown for Blocked, which is
 * hidden by default. Under the default view that's the blocked items, and the note says so.
 */
export function HiddenNote({
  count,
  view,
  onViewChange,
}: {
  count: number;
  view: ListSearch;
  onViewChange: (view: ListSearch) => void;
}) {
  const hidden = SHOWN_STATES.filter((state) => (view[state] ?? DEFAULT_MODES[state]) === "hidden");
  const kind = hidden.length === 1 && hidden[0] === "blocked" ? "blocked " : "";
  const show = () =>
    onViewChange({
      ...view,
      ...Object.fromEntries(hidden.map((state) => [state, DEFAULT_MODES[state] === "hidden" ? "shown" : undefined])),
    });
  return (
    <p className="mt-6 text-center text-sm text-muted">
      {count === 1 ? `1 ${kind}item is` : `${count} ${kind}items are`} hidden.{" "}
      <button type="button" onClick={show} className="underline hover:text-ink">
        {count === 1 ? "Show it" : "Show them"}
      </button>
    </p>
  );
}

/**
 * The heaps directly under this one, as a card of rows that open them (ux.md, The list). Each row has the heap's own
 * open count and the total with everything below it. Not filtered, sorted or selectable: they are places to go, not
 * items.
 */
function HeapsUnder({ heapId, team }: { heapId: string; team: string }) {
  const { data: me } = useMe();
  const children = directChildren(me?.teams.find((t) => t.slug === team)?.heaps, heapId);
  if (children.length === 0) return null;
  return (
    <Section title="Heaps">
      <ul className="overflow-hidden rounded-xl border border-line bg-surface">
        {children.map((heap) => {
          const count = heapCount(heap.open_count, heap.total_open_count);
          return (
            <li key={heap.id} className="border-t border-line first:border-t-0">
              <Link
                to="/teams/$team/heaps/$heap"
                params={{ team, heap: heap.slug }}
                aria-label={`${heap.name}, heap, ${count.map((part) => part.text).join(", ")}`}
                className={`${rowClass} focus-visible:-outline-offset-2 max-sm:rounded-none sm:rounded-none`}
              >
                <span
                  aria-hidden="true"
                  className="flex size-6 shrink-0 items-center justify-center rounded-md bg-sunken text-ink-soft"
                >
                  <Layers className="size-3.5" />
                </span>
                <span className="min-w-0 flex-1 font-medium break-words">{heap.name}</span>
                <span className="shrink-0 text-[13px] text-muted tabular-nums">
                  {count.map((part, i) => (
                    <Fragment key={part.text}>
                      {i > 0 && " · "}
                      <span className={part.className}>{part.text}</span>
                    </Fragment>
                  ))}
                </span>
                <ChevronRight aria-hidden="true" className="size-4 shrink-0 text-muted" />
              </Link>
            </li>
          );
        })}
      </ul>
    </Section>
  );
}

/**
 * The parts of a heap row's count: "3 open" when nothing is below it, "3 open · 15 in all" when items are, "12 in all"
 * when only the heaps below have any, and a dimmed "0 open" when there are none anywhere.
 */
function heapCount(own: number, total: number): { text: string; className?: string }[] {
  if (total === 0) return [{ text: "0 open", className: "text-muted/60" }];
  if (own === 0) return [{ text: `${total} in all` }];
  if (total === own) return [{ text: `${own} open` }];
  return [{ text: `${own} open` }, { text: `${total} in all`, className: "text-ink-soft" }];
}

export function Section({ title, children }: { title: string | undefined; children: ReactNode }) {
  return (
    <section aria-label={title} className="mt-6">
      {title && <h2 className="mb-1 px-2 text-xs font-semibold tracking-wide text-muted uppercase">{title}</h2>}
      {children}
    </section>
  );
}

/**
 * The ranked group, whose rows can be placed by hand while `placing`. It is one component either way, so the rows keep
 * their place (and the focus) when placing turns on or off, as a list of two becomes a list of one.
 */
function RankedRows({ list, placing, ...props }: ItemListProps & { list: RankedList; placing: boolean }) {
  const place = usePlaceRows(props.heapRef, list);
  return <ItemList {...props} placing={placing ? place : undefined} />;
}

/** The active heaps directly under the heap `parentId`, from a team's heaps. */
function directChildren<H extends { parent_id?: string | null; archived: boolean }>(
  heaps: H[] | undefined,
  parentId: string,
) {
  return heaps?.filter((heap) => heap.parent_id === parentId && !heap.archived) ?? [];
}

/**
 * What a row needs to open its item over this list, which also keeps the list's search; `opensFull` opens it full
 * screen (ux.md, The item §23). A row of a heap under this one names that heap.
 */
function childRowProps(parent: HeapRef, child: HeapSummary | undefined, key: string, opensFull: boolean) {
  const full = opensFull ? { full: 1 as const } : {};
  return child
    ? {
        heapLabel: { text: child.name, heap: { team: parent.team, heap: child.slug } },
        link: {
          to: "/teams/$team/heaps/$heap/items/$item",
          params: { ...parent, item: key },
          search: (prev: object) => ({ ...prev, in: child.slug, ...full }),
        } satisfies LinkProps,
      }
    : {
        // Over a child's item, the parent's own row opens its item in the parent, not in the child `in` names.
        link: {
          to: "/teams/$team/heaps/$heap/items/$item",
          params: { ...parent, item: key },
          search: (prev: object) => ({ ...prev, in: undefined, ...full }),
        } satisfies LinkProps,
      };
}

type ItemListProps = {
  entries: RankedItem[];
  heapRef: HeapRef;
  itemKey: string | undefined;
  /** The slug of the heap under this one that the open item is in, if it isn't this heap's own. */
  itemHeap: string | undefined;
  /** The heaps under this one whose items the list holds, by ID. */
  childHeaps: ReadonlyMap<string, HeapSummary>;
  filters: RowFilters;
  onChangeState: ChangeState;
  compact: (entry: RankedItem) => boolean;
  select: SelectState | undefined;
};

/** With `compact`, a row leaves out why it ranks where it does, so pinned in-progress rows don't crowd the list. */
function ItemList({
  entries,
  heapRef,
  itemKey,
  itemHeap,
  childHeaps,
  filters,
  onChangeState,
  compact,
  select,
  placing,
}: ItemListProps & {
  /** Set for the group whose rows can be placed by hand: the drag over the list, and what each row needs. */
  placing?: ReturnType<typeof usePlaceRows>;
}) {
  const opensFull = useOpensFullScreen();
  return (
    <ol
      ref={placing?.listRef}
      className={`flex flex-col ${placing ? "relative" : ""} ${placing?.active ? "select-none" : ""}`}
    >
      <AnimatePresence initial={false}>
        {entries.map((entry, index) => {
          const child = childHeaps.get(entry.item.heap_id);
          const selected = entry.item.key === itemKey && child?.slug === itemHeap;
          const selection = select && {
            selected: select.selected.has(entry.item.id),
            onToggle: (range: boolean) => select.onToggle(entry.item.id, range),
          };
          return child ? (
            <ChildRow
              key={entry.item.id}
              entry={entry}
              parent={heapRef}
              child={child}
              selected={selected}
              itemOpen={itemKey !== undefined}
              compact={compact(entry)}
              filters={filters}
              selection={selection}
            />
          ) : (
            <ItemRow
              key={entry.item.id}
              entry={entry}
              heapRef={heapRef}
              selected={selected}
              itemOpen={itemKey !== undefined}
              compact={compact(entry)}
              filters={filters}
              {...childRowProps(heapRef, undefined, entry.item.key, opensFull)}
              onChangeState={onChangeState}
              place={placing?.rowPlace(entry.item.id, index)}
              selection={selection}
            />
          );
        })}
      </AnimatePresence>
      {placing?.lineY != null && (
        <li
          aria-hidden="true"
          className="pointer-events-none absolute inset-x-0 h-0.5 bg-accent"
          style={{ top: placing.lineY - 1 }}
        />
      )}
    </ol>
  );
}

/**
 * A row of an item of a heap under this one. It changes the item's state in its own heap, so each row has its own
 * change, and the question to take the item back from an agent, as the rows of All items do. It opens the item over
 * this list, with the heap in `in`, and is selected in select mode like this heap's own rows. No offer to start the
 * next item after Done: this heap's list isn't the child's.
 */
function ChildRow({
  entry,
  parent,
  child,
  selected,
  itemOpen,
  compact,
  filters,
  selection,
}: {
  entry: RankedItem;
  parent: HeapRef;
  child: HeapSummary;
  selected: boolean;
  itemOpen: boolean;
  compact: boolean;
  filters: RowFilters;
  selection: ComponentProps<typeof ItemRow>["selection"];
}) {
  const heapRef = { team: parent.team, heap: child.slug };
  const changeState = useChangeState(heapRef, undefined);
  const agentConfirm = useConfirmAgentStateChange(changeState.run);
  const opensFull = useOpensFullScreen();
  return (
    <>
      <ItemRow
        entry={entry}
        heapRef={heapRef}
        selected={selected}
        itemOpen={itemOpen}
        compact={compact}
        filters={filters}
        selection={selection}
        onChangeState={agentConfirm.onChangeState}
        {...childRowProps(parent, child, entry.item.key, opensFull)}
      />
      {agentConfirm.confirm}
    </>
  );
}
