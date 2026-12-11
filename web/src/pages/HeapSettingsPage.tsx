import { Link, Outlet } from "@tanstack/react-router";
import { ArrowDown, ArrowUp, ChevronDown, Plus, X } from "lucide-react";
import { Fragment, useEffect, useId, useRef, useState, type FormEvent } from "react";
import { ToggleButton, ToggleButtonGroup, type Key } from "react-aria-components";

import { ApiProblem, requestIdOf, type HeapRef } from "../api/client";
import type { Heap, HeapLink } from "../api/schema";
import { useDefaultHeap, useHeap, useSetHeapPriority, useUpdateHeap } from "../api/queries/heaps";
import { useMe } from "../api/queries/me";
import { archivedParent, useArchiveHeap } from "../components/archiveHeap";
import { HistoryDisclosure } from "../components/AuditHistory";
import { compactButtonClass } from "../components/buttons";
import { choiceButtonClass } from "../components/ChoiceButtons";
import { LazyMarkdownEditor } from "../components/LazyMarkdownEditor";
import { linkClass, Markdown } from "../components/Markdown";
import { heapsUnder, treeOrder } from "../components/heapTree";
import { NameForm } from "../components/NameForm";
import { NewHeapLink } from "../components/NewHeapLink";
import { PopoverSheet } from "../components/PopoverSheet";
import { ProblemText, problemMessage } from "../components/ProblemText";
import { cardClass, cardTitleClass, inputClass, nameFormClasses } from "./settingsForm";
import { RequestId } from "../components/RequestId";
import { Saving } from "../components/Saving";
import { SheetChoice } from "../components/Sheet";
import { Switch } from "../components/Switch";
import { useFocusAfterRender } from "../components/useFocusAfterRender";
import { useToast } from "../components/UndoToast";

// A tab is a link, so each one has its own address and Back steps between them. The active one is underlined in the
// accent, as the router marks it.
// On a phone the five tabs are a little tighter, so they fit a 375 px screen and none hides off its edge.
const tabClass =
  "-mb-px flex min-h-11 shrink-0 items-center border-b-2 border-transparent px-3 text-sm font-medium max-sm:px-2 max-sm:text-[13px] text-ink-soft hover:text-ink data-[status=active]:border-accent data-[status=active]:text-ink";

/**
 * The heap's settings (ux.md, Heap settings): General (name, link name, agents, archive), Context, Tags, Parameters and
 * Ranking, each a tab with its own path under `/settings`. The tab's page renders below them.
 */
export function HeapSettingsLayout({ heap: heapRef }: { heap: HeapRef }) {
  const { data: heap } = useHeap(heapRef);
  return (
    <main>
      <h1 className="mt-6 mb-3 text-[22px] font-semibold tracking-[-0.015em] sm:mb-1">Settings</h1>
      {/* A phone's top bar already names the heap. */}
      {heap && <p className="mb-3 hidden text-sm text-muted sm:block">{heap.name}</p>}
      <nav aria-label="Settings" className="mb-6 flex gap-1 overflow-x-auto border-b border-line max-sm:gap-0">
        <Link
          to="/teams/$team/heaps/$heap/settings"
          params={heapRef}
          activeOptions={{ exact: true }}
          className={tabClass}
        >
          General
        </Link>
        <Link to="/teams/$team/heaps/$heap/settings/context" params={heapRef} className={tabClass}>
          Context
        </Link>
        <Link to="/teams/$team/heaps/$heap/settings/tags" params={heapRef} className={tabClass}>
          Tags
        </Link>
        <Link to="/teams/$team/heaps/$heap/settings/parameters" params={heapRef} className={tabClass}>
          Parameters
        </Link>
        <Link to="/teams/$team/heaps/$heap/settings/ranking" params={heapRef} className={tabClass}>
          Ranking
        </Link>
      </nav>
      <Outlet />
    </main>
  );
}

/**
 * The heap's name, its link name (the last part of its path), its agents and whether it's archived. Those who may
 * change them, as `allowed_actions` says, edit them in place; everyone else reads them.
 */
export function HeapGeneralSettings({ heap: heapRef }: { heap: HeapRef }) {
  const heap = useHeap(heapRef);
  const update = useUpdateHeap(heapRef.team);
  const { archive, unarchive, mutation: setArchived, confirm } = useArchiveHeap(heapRef.team);
  const { data: me } = useMe();
  // What the link name field holds, for the new path under it while it's being changed.
  const [slugDraft, setSlugDraft] = useState("");

  // A failed refetch keeps the data, so what is on screen (and any draft in it) stays; the error shows only without it.
  if (!heap.data) {
    if (heap.isError) {
      return (
        <>
          <p role="alert" className="py-16 text-center text-overdue-ink">
            {heap.error.message}
          </p>
          <RequestId error={heap.error} className="justify-center" />
        </>
      );
    }
    return <p className="py-16 text-center text-muted">Loading…</p>;
  }

  const data = heap.data;
  const can = (action: (typeof data.allowed_actions)[number]) => data.allowed_actions.includes(action);
  const archived = data.archived_at !== null;
  const archiveAction = archived ? "unarchive" : "archive";
  const parentFirst = archivedParent(me, heapRef.team, data);
  const save = (patch: { name: string } | { slug: string }) => update.mutate({ heap: data, patch });
  const newSlug = can("rename") ? slugDraft.trim() : "";
  const slugChanging = newSlug !== "" && newSlug !== data.slug;

  return (
    <div className="flex flex-col gap-4 sm:gap-6">
      <section aria-labelledby="heap-details" className={cardClass}>
        <h2 id="heap-details" className={cardTitleClass}>
          Details
        </h2>
        <dl className="mt-4 flex flex-col gap-[18px]">
          <div>
            <dt className="mb-1.5 text-sm font-medium text-ink">Name</dt>
            <dd className="flex sm:max-w-[360px]">
              {can("rename") ? (
                <NameForm
                  label="Heap name"
                  value={data.name}
                  pending={update.isPending}
                  error={update.variables && "name" in update.variables.patch ? update.error : null}
                  onSave={(name) => save({ name })}
                  classes={nameFormClasses}
                />
              ) : (
                <span className="text-sm text-ink-soft">{data.name}</span>
              )}
            </dd>
            {/* The team's root heap has no parent and follows the team's name. */}
            {data.parent_id === null && (
              <p className="mt-2 text-xs/normal text-muted max-sm:text-[13px]">
                Follows the team&apos;s name. Rename the team to change it.
              </p>
            )}
          </div>
          <div>
            <dt className="mb-1.5 text-sm font-medium text-ink">Link name</dt>
            <dd className="flex min-w-0 items-start gap-1.5 text-sm text-muted">
              {/* Level with the input, also when Save and Cancel wrap under it on a phone. */}
              <span aria-hidden="true" className="flex min-h-[38px] items-center pointer-coarse:min-h-11">
                /heaps/
              </span>
              {can("rename") ? (
                <NameForm
                  label="Heap link name"
                  value={data.slug}
                  maxLength={39}
                  pending={update.isPending}
                  error={update.variables && "slug" in update.variables.patch ? update.error : null}
                  onSave={(slug) => save({ slug: slug.trim() })}
                  onDraftChange={setSlugDraft}
                  classes={nameFormClasses}
                />
              ) : (
                <span className="flex min-h-[38px] items-center text-ink-soft pointer-coarse:min-h-11">
                  {data.slug}
                </span>
              )}
            </dd>
            {/* Only those who may change the link name are warned about changing it. */}
            {can("rename") && (
              <p className="mt-2 text-xs/normal text-muted max-sm:text-[13px]">
                {slugChanging && (
                  <>
                    <NewHeapLink team={heapRef.team} slug={newSlug} />.{" "}
                  </>
                )}
                Changing it changes the heap&apos;s links; old links stop working.
              </p>
            )}
          </div>
        </dl>
        {can("view_history") && <HistoryDisclosure scope={{ team: heapRef.team }} entityId={data.id} />}
      </section>

      {/* Setting a parent takes the permission renaming does, which an archived heap lacks. */}
      <ParentCard team={heapRef.team} heap={data} canSet={can("rename")} />

      <AgentsCard team={heapRef.team} heap={data} canSet={can("set_agents_prepare")} />

      <PriorityCard team={heapRef.team} heap={data} canSet={can("set_priority")} />

      {/* The default heap is the same kind of per-person setting as the priority, so it shows where that does. */}
      <DefaultHeapCard team={heapRef.team} heap={data} canSet={can("set_priority")} />

      {can(archiveAction) && (
        <section aria-labelledby="heap-archive" className={cardClass}>
          <h2 id="heap-archive" className={cardTitleClass}>
            {archived ? "Archived" : "Archive"}
          </h2>
          <p className="mt-2 text-sm/normal text-ink-soft">
            {archived
              ? "This heap is read-only. Unarchive it to add and change items again."
              : "An archived heap keeps its items but becomes read-only. It can be unarchived at any time."}
          </p>
          <div className="mt-4 flex flex-wrap items-center gap-3">
            <button
              type="button"
              disabled={setArchived.isPending || parentFirst !== undefined}
              aria-busy={setArchived.isPending || undefined}
              onClick={() => (archived ? unarchive(data) : archive(data))}
              className={`${archived ? compactButtonClass.bordered : compactButtonClass.borderedDanger} max-sm:w-full`}
            >
              <Saving pending={setArchived.isPending} />
              {archived ? "Unarchive heap" : "Archive heap"}
            </button>
            {parentFirst && (
              <p className="text-sm text-ink-soft">
                Unarchive{" "}
                <Link
                  to="/teams/$team/heaps/$heap"
                  params={{ team: heapRef.team, heap: parentFirst.slug }}
                  className="underline"
                >
                  {parentFirst.name}
                </Link>{" "}
                first.
              </p>
            )}
            <ProblemText error={setArchived.error} className="text-overdue-ink" />
          </div>
          {confirm}
        </section>
      )}
    </div>
  );
}

/**
 * Where the heap sits in the team's tree (ux.md, Heap settings): for those who may set it, a picker that saves as one
 * is chosen and offers Undo in the toast; everyone else reads it. Neither the heap nor a heap under it is offered, as
 * either would make a cycle. Its own mutation, so its error doesn't mix with the name forms'.
 */
function ParentCard({ team, heap, canSet }: { team: string; heap: Heap; canSet: boolean }) {
  const { data: me } = useMe();
  const update = useUpdateHeap(team);
  const setToast = useToast();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const heaps = me?.teams.find((t) => t.slug === team)?.heaps ?? [];
  const parent = heaps.find((h) => h.id === heap.parent_id);
  const children = heaps.filter((h) => h.parent_id === heap.id && !h.archived);

  // The tree without this heap and the heaps under it.
  const under = heapsUnder(heaps, heap.id);
  const choices = treeOrder(heaps.filter((h) => !h.archived && h.id !== heap.id && !under.has(h.id)));

  const pick = (parentId: string) => {
    setOpen(false);
    const previous = heap.parent_id;
    update.mutateAsync({ heap, patch: { parent_id: parentId } }).then(
      (saved) => {
        const under = heaps.find((h) => h.id === parentId);
        setToast({
          message: `“${saved.name}” is under ${under?.name} now.`,
          undo: () =>
            update.mutateAsync({ heap: saved, patch: { parent_id: previous } }).then(undefined, (error: Error) => {
              // Said once, in the toast: not again under the card.
              update.reset();
              setToast({ message: problemMessage(error), error: true, requestId: requestIdOf(error) });
            }),
        });
      },
      // The error shows under the card, from `update.error`.
      () => undefined,
    );
  };

  return (
    <section aria-labelledby="heap-parent" className={cardClass}>
      <h2 id="heap-parent" className={cardTitleClass}>
        Parent
      </h2>
      {canSet ? (
        <>
          <button
            ref={trigger}
            type="button"
            aria-haspopup="dialog"
            aria-expanded={open}
            // Shut until the save and its refetches are over, so a pick is never dropped while the last one lands. Not
            // `disabled`, which would drop the focus the picker hands back to it.
            aria-disabled={update.isPending || undefined}
            aria-busy={update.isPending || undefined}
            onClick={() => !update.isPending && setOpen(true)}
            className="mt-3 flex min-h-9 max-w-full items-center gap-2 rounded-lg border border-line-strong bg-surface px-3 text-sm outline-offset-2 hover:border-muted focus-visible:outline-2 focus-visible:outline-accent max-sm:w-full pointer-coarse:min-h-11"
          >
            <span className="sr-only">Parent: </span>
            <span className="truncate">{parent?.name}</span>
            {update.isPending ? (
              <Saving pending />
            ) : (
              <ChevronDown aria-hidden="true" className="size-4 shrink-0 text-muted" />
            )}
          </button>
          <PopoverSheet
            title="Parent"
            triggerRef={trigger}
            isOpen={open}
            onClose={() => setOpen(false)}
            placement="bottom start"
            size="narrow"
            scrollBody
          >
            <ToggleButtonGroup
              aria-label="Parent"
              orientation="vertical"
              selectionMode="single"
              disallowEmptySelection
              selectedKeys={heap.parent_id ? [heap.parent_id] : []}
              onSelectionChange={(keys: Set<Key>) => {
                const [picked] = [...keys];
                if (picked === undefined) return;
                pick(String(picked));
              }}
              className="flex min-h-0 flex-col overflow-y-auto"
            >
              {choices.map(({ heap: choice, depth }) => (
                <SheetChoice key={choice.id} id={choice.id}>
                  <span style={{ paddingLeft: `${depth}rem` }}>{choice.name}</span>
                </SheetChoice>
              ))}
            </ToggleButtonGroup>
          </PopoverSheet>
        </>
      ) : (
        <p className="mt-3 text-sm">
          {parent ? (
            <>
              Under{" "}
              <Link
                to="/teams/$team/heaps/$heap"
                params={{ team, heap: parent.slug }}
                className="text-accent-ink underline"
              >
                {parent.name}
              </Link>
            </>
          ) : (
            "The team's root heap"
          )}
        </p>
      )}
      {children.length > 0 && (
        <p className="mt-3 text-sm text-ink-soft">
          Heaps under it:{" "}
          {children.map((child, at) => (
            <Fragment key={child.id}>
              {at > 0 && ", "}
              <Link
                to="/teams/$team/heaps/$heap"
                params={{ team, heap: child.slug }}
                className="text-accent-ink underline"
              >
                {child.name}
              </Link>
            </Fragment>
          ))}
        </p>
      )}
      <ProblemText error={update.error} className="mt-2 text-overdue-ink" />
    </section>
  );
}

/**
 * Whether agents prepare the notes added to the heap (ux.md, Heap settings): a switch that saves as it is turned, for
 * those who may set it, as `allowed_actions` says; everyone else, and everyone in an archived heap, reads the value.
 * Its own mutation, so its error doesn't mix with the name forms'.
 */
function AgentsCard({ team, heap, canSet }: { team: string; heap: Heap; canSet: boolean }) {
  const update = useUpdateHeap(team);
  // The value being saved shows at once, and the saved one once the save is over.
  const on = update.isPending ? (update.variables.patch.agents_prepare ?? heap.agents_prepare) : heap.agents_prepare;
  return (
    <section aria-labelledby="heap-agents" className={cardClass}>
      <h2 id="heap-agents" className={cardTitleClass}>
        Agents
      </h2>
      {canSet ? (
        <Switch
          isSelected={on}
          // Read-only while it saves, so a second turn can't send the old version; unlike disabled, it keeps focus.
          isReadOnly={update.isPending}
          onChange={(agentsPrepare) => update.mutate({ heap, patch: { agents_prepare: agentsPrepare } })}
          className="mt-3 min-h-9 pointer-coarse:min-h-11"
        >
          Agents prepare new notes
          <Saving pending={update.isPending} />
        </Switch>
      ) : (
        <p className="mt-3 text-sm font-medium">Agents prepare new notes: {on ? "on" : "off"}</p>
      )}
      <p className="mt-2 text-sm/normal text-ink-soft">
        Each note added here goes to the agent of whoever adds it, when their agent takes work from this heap. It fills
        in the note's context, or makes it a defined task when it's small and clear, then gives it back to them.
      </p>
      <ProblemText error={update.error} className="mt-2 text-overdue-ink" />
    </section>
  );
}

const PRIORITIES = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] as const;

/**
 * The caller's own priority for the heap, 1 to 10 (ux.md, Heap settings): a row of numbers that saves as one is
 * pressed, as the Agents switch does. Five a row on a phone, where ten don't fit. Not the Ranking tab's factor weights.
 */
function PriorityCard({ team, heap, canSet }: { team: string; heap: Heap; canSet: boolean }) {
  const setPriority = useSetHeapPriority(team);
  const hintId = useId();
  // The value being saved shows at once, and the saved one once the save is over.
  const priority = setPriority.isPending ? setPriority.variables.priority : heap.priority;
  return (
    <section aria-labelledby="heap-priority" className={cardClass}>
      <h2 id="heap-priority" className={cardTitleClass}>
        Your priority
      </h2>
      {canSet ? (
        <ToggleButtonGroup
          aria-labelledby="heap-priority"
          selectionMode="single"
          disallowEmptySelection
          selectedKeys={[String(priority)]}
          onSelectionChange={(keys) => {
            const [picked] = [...keys];
            if (picked !== undefined && !setPriority.isPending) {
              setPriority.mutate({ heap, priority: Number(picked) });
            }
          }}
          className="mt-3 grid grid-cols-5 gap-1 sm:flex sm:flex-wrap"
        >
          {PRIORITIES.map((value) => (
            // On each button: the group passes no `aria-describedby` on, so a screen reader would never hear the hint.
            <ToggleButton
              key={value}
              id={String(value)}
              aria-describedby={hintId}
              className={`${choiceButtonClass} gap-1.5 rounded-lg sm:w-10`}
            >
              <Saving pending={setPriority.isPending && priority === value} />
              {value}
            </ToggleButton>
          ))}
        </ToggleButtonGroup>
      ) : (
        <p className="mt-3 text-sm font-medium">Your priority: {priority}</p>
      )}
      <p id={hintId} className="mt-2 text-sm/normal text-ink-soft">
        How this heap ranks against your other heaps in Waiting for me and the agents&apos; queue: its items&apos;
        scores are multiplied by this. 1 to 10. Only you see it.
      </p>
      <ProblemText error={setPriority.error} className="mt-2 text-overdue-ink" />
    </section>
  );
}

/**
 * Whether the heap is the caller's default heap, which Upheap opens on (ux.md, Heap settings): a button that saves as
 * it is pressed and keeps focus as its label changes.
 */
function DefaultHeapCard({ team, heap, canSet }: { team: string; heap: Heap; canSet: boolean }) {
  const { data: me } = useMe();
  const setDefault = useDefaultHeap(team);
  if (!canSet || !me) return null;
  const isDefault = me.default_heap === heap.id;
  return (
    <section aria-labelledby="heap-default" className={cardClass}>
      <h2 id="heap-default" className={cardTitleClass}>
        Default heap
      </h2>
      <p className="mt-2 text-sm/normal text-ink-soft">
        {isDefault
          ? "This is your default heap: Upheap opens on it while it's active."
          : "Upheap opens on your default heap, on every device. Only you see it."}
      </p>
      <div className="mt-4 flex flex-wrap items-center gap-3">
        <button
          type="button"
          // Not `disabled` while it saves, which would drop the focus the button keeps as its label changes.
          aria-disabled={setDefault.isPending || undefined}
          aria-busy={setDefault.isPending || undefined}
          onClick={() => !setDefault.isPending && setDefault.mutate({ heap, makeDefault: !isDefault })}
          className={`${compactButtonClass.bordered} max-sm:w-full`}
        >
          <Saving pending={setDefault.isPending} />
          {isDefault ? "Clear" : "Make this my default heap"}
        </button>
      </div>
      <ProblemText error={setDefault.error} className="mt-2 text-overdue-ink" />
    </section>
  );
}

/**
 * The Context tab (ux.md, Heap settings): the heap's links card and its context card, with the same loading and error handling as General.
 */
export function HeapContextSettings({ heap: heapRef }: { heap: HeapRef }) {
  const heap = useHeap(heapRef);
  // A failed refetch keeps the data; the error shows only without it.
  if (!heap.data) {
    if (heap.isError) {
      return (
        <>
          <p role="alert" className="py-16 text-center text-overdue-ink">
            {heap.error.message}
          </p>
          <RequestId error={heap.error} className="justify-center" />
        </>
      );
    }
    return <p className="py-16 text-center text-muted">Loading…</p>;
  }
  const data = heap.data;
  return (
    <div className="flex flex-col gap-4 sm:gap-6">
      {data.origin && (
        <p className="text-sm text-ink-soft">
          From:{" "}
          <Link
            to="/teams/$team/heaps/$heap/items/$item"
            params={{ team: data.origin.heap.team_slug, heap: data.origin.heap.slug, item: data.origin.key }}
            search={true}
            className="text-accent-ink underline"
          >
            “{data.origin.title}”, a note in {data.origin.heap.name}
          </Link>
        </p>
      )}
      <HeapLinksCard team={heapRef.team} heap={data} canEdit={data.allowed_actions.includes("edit_links")} />
      <HeapContextCard team={heapRef.team} heap={data} canEdit={data.allowed_actions.includes("edit_context")} />
    </div>
  );
}

/** A link being edited: the heap's link with an ID of its own, so a row keeps its place in the form as others move. */
type LinkRow = HeapLink & { id: number };

/**
 * The heap's named links: a list to read, with an Edit button that turns the card into a form of rows (ux.md, Heap
 * settings). The draft is local state from the press of Edit, so a refetch of the heap doesn't touch it; a failed save
 * keeps the form and the draft open, and shows the problem, which words a version conflict too. Escape does nothing.
 */
function HeapLinksCard({ team, heap, canEdit }: { team: string; heap: Heap; canEdit: boolean }) {
  const update = useUpdateHeap(team);
  const [rows, setRows] = useState<LinkRow[] | null>(null);
  const nextId = useRef(0);
  const editButton = useRef<HTMLButtonElement>(null);
  const addButton = useRef<HTMLButtonElement>(null);
  const focusAfterRender = useFocusAfterRender();
  // Set when the form closes, so focus goes to the Edit button once it is back.
  const refocus = useRef(false);
  const editing = rows !== null;
  useEffect(() => {
    if (!editing && refocus.current) {
      refocus.current = false;
      editButton.current?.focus();
    }
  }, [editing]);
  const nameInput = (id: number) => () => document.querySelector<HTMLInputElement>(`[data-link-name="${id}"]`);

  const close = () => {
    refocus.current = true;
    setRows(null);
    update.reset();
  };
  const edit = () => {
    update.reset();
    const copied = heap.links.map((link) => ({ ...link, id: nextId.current++ }));
    setRows(copied);
    if (copied.length === 0) focusAfterRender(() => addButton.current);
  };
  const change = (id: number, field: "name" | "url", value: string) =>
    setRows((current) => current?.map((row) => (row.id === id ? { ...row, [field]: value } : row)) ?? null);
  const move = (index: number, by: -1 | 1) =>
    setRows((current) => {
      if (!current) return current;
      const next = [...current];
      const [moved] = next.splice(index, 1);
      if (moved) next.splice(index + by, 0, moved);
      return next;
    });
  const add = () => {
    const id = nextId.current++;
    setRows((current) => [...(current ?? []), { id, name: "", url: "" }]);
    focusAfterRender(nameInput(id));
  };
  const remove = (index: number) => {
    if (!rows) return;
    // The focus goes to the row that takes its place, else the one before it, else "Add a link".
    const neighbour = rows[index + 1] ?? rows[index - 1];
    setRows(rows.filter((_, at) => at !== index));
    focusAfterRender(neighbour ? nameInput(neighbour.id) : () => addButton.current);
  };
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!rows) return;
    update.mutate({ heap, patch: { links: rows.map(({ name, url }) => ({ name, url })) } }, { onSuccess: close });
  };

  return (
    <section aria-labelledby="heap-links" className={cardClass}>
      <h2 id="heap-links" className={cardTitleClass}>
        Links
      </h2>
      {rows ? (
        <form onSubmit={submit} className="mt-3 flex flex-col gap-2">
          {rows.map((row, index) => (
            <div key={row.id} className="flex flex-wrap items-center gap-2">
              <input
                aria-label={`Link ${index + 1} name`}
                data-link-name={row.id}
                value={row.name}
                maxLength={200}
                onChange={(e) => change(row.id, "name", e.target.value)}
                className={`${inputClass} max-sm:basis-full sm:flex-1`}
              />
              <input
                aria-label={`Link ${index + 1} address`}
                inputMode="url"
                value={row.url}
                maxLength={2000}
                placeholder="https://…"
                onChange={(e) => change(row.id, "url", e.target.value)}
                className={`${inputClass} max-sm:basis-full sm:flex-[2]`}
              />
              <button
                type="button"
                disabled={index === 0}
                onClick={() => move(index, -1)}
                aria-label={`Move link ${index + 1} up`}
                className={compactButtonClass.icon}
              >
                <ArrowUp aria-hidden="true" className="size-4" />
              </button>
              <button
                type="button"
                disabled={index === rows.length - 1}
                onClick={() => move(index, 1)}
                aria-label={`Move link ${index + 1} down`}
                className={compactButtonClass.icon}
              >
                <ArrowDown aria-hidden="true" className="size-4" />
              </button>
              <button
                type="button"
                onClick={() => remove(index)}
                aria-label={`Remove link ${index + 1}`}
                className={compactButtonClass.icon}
              >
                <X aria-hidden="true" className="size-4" />
              </button>
            </div>
          ))}
          <button
            ref={addButton}
            type="button"
            onClick={add}
            className="-ml-1 flex min-h-9 items-center gap-2 self-start rounded-lg px-1 text-sm text-ink-soft hover:text-ink pointer-coarse:min-h-11"
          >
            <Plus aria-hidden="true" className="size-4" />
            Add a link
          </button>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            <button
              type="submit"
              disabled={update.isPending}
              aria-busy={update.isPending || undefined}
              className={`${compactButtonClass.primary} max-sm:flex-1`}
            >
              <Saving pending={update.isPending} />
              Save
            </button>
            <button type="button" onClick={close} className={`${compactButtonClass.quiet} max-sm:flex-1`}>
              Cancel
            </button>
            {update.error instanceof ApiProblem && update.error.code === "version_conflict" ? (
              <p role="alert" className="basis-full text-sm text-overdue-ink">
                Someone else changed this heap meanwhile. Save again to replace their links with yours.
              </p>
            ) : (
              <ProblemText error={update.error} className="text-overdue-ink" />
            )}
          </div>
        </form>
      ) : (
        <>
          {heap.links.length > 0 || heap.jira_link ? (
            <ul className="mt-2 flex flex-col gap-1 text-sm/normal">
              {heap.jira_link && (
                <li className="break-words">
                  <a
                    href={heap.jira_link.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    title={heap.jira_link.url}
                    className={linkClass}
                  >
                    Jira epic {heap.jira_link.epic_key}
                  </a>
                  {heap.jira_link.last_error && <span className="block text-muted">{heap.jira_link.last_error}</span>}
                </li>
              )}
              {heap.links.map((link) => (
                <li key={link.name} className="break-words">
                  <a href={link.url} target="_blank" rel="noopener noreferrer" title={link.url} className={linkClass}>
                    {link.name}
                  </a>
                </li>
              ))}
            </ul>
          ) : (
            <p className="mt-2 text-sm/normal text-muted">
              Named links to where this heap&apos;s work lives: a repository, docs, a dashboard. Agents get them with
              the context.
            </p>
          )}
          {canEdit && (
            <button
              ref={editButton}
              type="button"
              onClick={edit}
              className={`${compactButtonClass.bordered} mt-4 max-sm:w-full`}
            >
              Edit
            </button>
          )}
        </>
      )}
    </section>
  );
}

/**
 * The heap's context, as Markdown text: read in place, with an Edit button that turns the card into a form (ux.md, Heap
 * settings). The draft is local state from the press of Edit, so a refetch of the heap doesn't touch it; a failed
 * save keeps the form and the draft open. Escape does nothing, so a long draft is never lost to a stray key.
 */
function HeapContextCard({ team, heap, canEdit }: { team: string; heap: Heap; canEdit: boolean }) {
  // Its own mutation, so resetting its error leaves the name forms' saves alone.
  const update = useUpdateHeap(team);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  // The context when Edit was pressed, to tell whether a conflict changed the context or only the rest of the heap.
  const [startedFrom, setStartedFrom] = useState<string | null>(null);
  // Set when a save finds the heap changed meanwhile; the heap is refetched, so `heap.context` is the saved one.
  const [conflicted, setConflicted] = useState(false);
  const editButton = useRef<HTMLButtonElement>(null);
  // Set when the form closes, so focus goes to the Edit button once it is back.
  const refocus = useRef(false);
  useEffect(() => {
    if (!editing && refocus.current) {
      refocus.current = false;
      editButton.current?.focus();
    }
  }, [editing]);

  const close = () => {
    refocus.current = true;
    setEditing(false);
    setConflicted(false);
    update.reset();
  };
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    update.mutate(
      { heap, patch: { context: draft.trim() === "" ? null : draft } },
      {
        onSuccess: close,
        onError: (e) => setConflicted(e instanceof ApiProblem && e.code === "version_conflict"),
      },
    );
  };
  const error = update.error;
  const conflictShown = conflicted && error instanceof ApiProblem && error.code === "version_conflict";
  // A rename or a weights save moves the heap's version too, and leaves nothing of theirs to show.
  const contextChanged = conflictShown && (heap.context ?? null) !== startedFrom;

  return (
    <section aria-labelledby="heap-context" className={cardClass}>
      <h2 id="heap-context" className={cardTitleClass}>
        Context
      </h2>
      {editing ? (
        <form onSubmit={submit} className="mt-3 flex flex-wrap items-center gap-2">
          {contextChanged && (
            <div className="w-full">
              <h3 className="text-sm/normal font-medium text-ink">Saved meanwhile</h3>
              <div className="mt-1 rounded-md border border-line bg-canvas p-3">
                {heap.context ? (
                  <Markdown text={heap.context} className="text-ink-soft" />
                ) : (
                  <p className="text-sm/normal text-ink-soft">No context.</p>
                )}
              </div>
            </div>
          )}
          <LazyMarkdownEditor
            aria-label="Heap context"
            value={draft}
            onChange={setDraft}
            autoFocus
            className="min-h-48 w-full rounded-lg border border-line bg-surface focus-within:border-accent"
          />
          <button
            type="submit"
            disabled={update.isPending}
            aria-busy={update.isPending || undefined}
            className={`${compactButtonClass.primary} max-sm:flex-1`}
          >
            <Saving pending={update.isPending} />
            Save
          </button>
          <button type="button" onClick={close} className={`${compactButtonClass.quiet} max-sm:flex-1`}>
            Cancel
          </button>
          {contextChanged ? (
            <p role="alert" className="basis-full text-sm text-overdue-ink">
              Someone else changed the context while you were editing. Their version is above; Save again to replace it
              with yours, or Cancel to keep theirs.
            </p>
          ) : conflictShown ? (
            <p role="alert" className="basis-full text-sm text-overdue-ink">
              The heap&apos;s settings changed while you were editing, but not its context. Save again to save yours.
            </p>
          ) : (
            <ProblemText error={error} className="text-overdue-ink" />
          )}
        </form>
      ) : (
        <>
          {heap.context ? (
            <div className="mt-2">
              <Markdown text={heap.context} className="text-ink-soft" />
            </div>
          ) : (
            <p className="mt-2 text-sm/normal text-muted">
              What the project is, where its repository and docs are, where its work is reviewed and what finishing a
              piece means.
            </p>
          )}
          {canEdit && (
            <button
              ref={editButton}
              type="button"
              onClick={() => {
                update.reset();
                setStartedFrom(heap.context ?? null);
                setDraft(heap.context ?? "");
                setEditing(true);
              }}
              className={`${compactButtonClass.bordered} mt-4 max-sm:w-full`}
            >
              Edit
            </button>
          )}
        </>
      )}
    </section>
  );
}
