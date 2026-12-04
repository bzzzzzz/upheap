import { Link } from "@tanstack/react-router";
import { ChevronDown, Plus } from "lucide-react";
import { useRef, useState } from "react";
import { Button, Menu, MenuSection, MenuTrigger } from "react-aria-components";

import { requestIdOf, type HeapRef } from "../api/client";
import type { AgentHeap, AgentHeapChange, DecisionRow, Me, ResultRow } from "../api/schema";
import { useAddAgentHeap, useAgentHeaps, useRemoveAgentHeap } from "../api/queries/agentHeaps";
import { useDecisions, useMe, useResults } from "../api/queries/me";
import { readDecisionsFolded, writeDecisionsFolded } from "../components/agentsStorage";
import { compactButtonClass } from "../components/buttons";
import { InlineConfirm } from "../components/InlineConfirm";
import { itemProblem } from "../components/itemProblems";
import { KIND_LABELS, STAGE_LABELS } from "../components/labels";
import { MenuEntry, MenuHeading, MenuPopover } from "../components/Menu";
import { RequestId } from "../components/RequestId";
import { Saving } from "../components/Saving";
import { teamName, titleTeam } from "../components/teamName";
import { useToast } from "../components/UndoToast";
import { useConfirmation } from "../components/useConfirmation";
import { useFocusAfterRender } from "../components/useFocusAfterRender";

/** How many Your decision rows show before "Show N more". */
const FIRST_DECISIONS = 5;

const heapOf = (row: { heap: { team_slug: string; slug: string } }): HeapRef => ({
  team: row.heap.team_slug,
  heap: row.heap.slug,
});

/** "Rotate the certs" link: opens the item over the page, and closing it comes back here. */
function ItemLink({ row }: { row: DecisionRow | ResultRow }) {
  return (
    <Link
      to="/teams/$team/heaps/$heap/items/$item"
      params={{ ...heapOf(row), item: row.item.key }}
      state={(prev) => ({ ...prev, closesBack: true })}
      data-row-link={row.item.key}
      // A finger gets a 44 px target: padding on an inline link grows what it catches without changing the line.
      className="font-medium text-accent-ink underline underline-offset-2 outline-none focus-visible:outline-2 focus-visible:outline-accent pointer-coarse:py-4"
    >
      {row.item.title}
    </Link>
  );
}

/** The heap's name, with its team's when the person is in more than one team (as Waiting for me names it). */
function heapName(row: DecisionRow | ResultRow, me: Me): string {
  const team = me.teams.length > 1 ? titleTeam(me, heapOf(row)) : undefined;
  return team ? `${row.heap.name} · ${team}` : row.heap.name;
}

/** "note, with context", "task, defined". */
const stageWords = (row: DecisionRow) =>
  `${KIND_LABELS[row.item.kind].toLowerCase()}${row.item.stage ? `, ${STAGE_LABELS[row.item.stage].toLowerCase()}` : ""}`;

/**
 * What agents finished across the person's heaps (ux.md, Agents): My agent's heaps, the heaps the person's agent takes
 * work from, folded at first, then Your decision, the items an agent brought to a stable
 * state that wait for the person, then the history of the runs that ended as reached, by day.
 */
export function AgentsPage() {
  const { data: me } = useMe();
  const decisions = useDecisions();
  const results = useResults();
  if (!me) return null;

  const rows = results.data?.pages.flatMap((page) => page.rows) ?? [];
  const decided = decisions.data?.rows ?? [];
  const pending = decisions.isPending || results.isPending;
  const failed = decisions.data === undefined || results.data === undefined;

  return (
    <main className="flex flex-col gap-3.5 text-sm max-sm:text-[15px]">
      <div className="mt-6 flex flex-col gap-1">
        <h1 className="text-[22px] font-semibold tracking-[-0.015em]">Agents</h1>
        <p className="text-[13px] text-ink-soft max-sm:text-sm">What agents finished, across your heaps.</p>
      </div>
      <AgentHeapsSection me={me} />
      {pending ? (
        <p className="py-16 text-center text-muted">Loading…</p>
      ) : failed ? (
        <>
          <p role="alert" className="py-16 text-center text-overdue-ink">
            {(decisions.error ?? results.error)?.message}
          </p>
          <RequestId error={decisions.error ?? results.error} className="justify-center" />
        </>
      ) : decisions.data.count === 0 && rows.length === 0 ? (
        <div className="py-16 text-center">
          <p>No agent has finished anything yet.</p>
          <p className="mt-1 text-[13px] text-muted">Start one in a terminal:</p>
          <pre className="mx-auto mt-2 w-fit rounded-lg border border-line bg-sunken px-3 py-2 text-left font-mono text-[13px]">
            upheap work run
          </pre>
        </div>
      ) : (
        <>
          {decisions.data.count > 0 && <DecisionsSection me={me} count={decisions.data.count} rows={decided} />}
          {rows.length > 0 && (
            <HistorySection
              me={me}
              rows={rows}
              hasMore={results.hasNextPage}
              loading={results.isFetchingNextPage}
              onMore={() => void results.fetchNextPage()}
            />
          )}
        </>
      )}
    </main>
  );
}

/** Your decision: folds to its heading, shows the first five rows, and the rest on "Show N more". */
function DecisionsSection({ me, count, rows }: { me: Me; count: number; rows: DecisionRow[] }) {
  const [folded, setFolded] = useState(readDecisionsFolded);
  // Not remembered: a reload starts with the first rows only.
  const [all, setAll] = useState(false);
  const shown = all ? rows : rows.slice(0, FIRST_DECISIONS);

  return (
    <section aria-label="Your decision" className="flex flex-col gap-1">
      <h2 className="text-base font-semibold">
        <button
          type="button"
          aria-expanded={!folded}
          onClick={() => {
            setFolded(!folded);
            writeDecisionsFolded(!folded);
          }}
          className="-ml-1 flex min-h-11 items-center gap-1.5 rounded-lg px-1 outline-none focus-visible:outline-2 focus-visible:outline-accent"
        >
          <ChevronDown aria-hidden="true" className={`size-4 text-ink-soft ${folded ? "-rotate-90" : ""}`} />
          Your decision · {count}
        </button>
      </h2>
      {!folded && (
        <>
          <ul className="flex flex-col divide-y divide-line">
            {shown.map((row) => (
              <li key={`${row.item.id}`} data-item={row.item.id} className="flex flex-col gap-0.5 py-2">
                <p className="flex flex-wrap items-baseline justify-between gap-x-3">
                  <ItemLink row={row} />
                  <span className="text-xs text-muted">{row.arrived}</span>
                </p>
                <p className="text-xs break-words text-muted">
                  {heapName(row, me)} · {row.became_label ?? stageWords(row)}
                </p>
              </li>
            ))}
          </ul>
          {rows.length > FIRST_DECISIONS && (
            <button
              type="button"
              onClick={() => setAll(!all)}
              className="min-h-11 self-start rounded-lg px-1 text-[13px] text-ink-soft underline underline-offset-2 outline-none hover:text-ink focus-visible:outline-2 focus-visible:outline-accent"
            >
              {all ? "Show less" : `Show ${rows.length - FIRST_DECISIONS} more`}
            </button>
          )}
          {count > rows.length && (
            <p className="text-[13px] text-muted">
              Showing the {rows.length} most important of {count}.
            </p>
          )}
        </>
      )}
    </section>
  );
}

/** The runs that ended as reached, grouped by the day they ended on. */
function HistorySection({
  me,
  rows,
  hasMore,
  loading,
  onMore,
}: {
  me: Me;
  rows: ResultRow[];
  hasMore: boolean;
  loading: boolean;
  onMore: () => void;
}) {
  const days: { day: string; label: string; rows: ResultRow[] }[] = [];
  for (const row of rows) {
    const last = days[days.length - 1];
    if (last?.day === row.day) last.rows.push(row);
    else days.push({ day: row.day, label: row.day_label, rows: [row] });
  }

  return (
    <section aria-label="History" className="flex flex-col gap-2">
      <h2 className="text-base font-semibold">History</h2>
      {days.map((group) => (
        <div key={group.day} className="flex flex-col">
          <h3 className="text-xs font-medium text-ink-soft">
            {group.label.charAt(0).toUpperCase() + group.label.slice(1)}
          </h3>
          <ul className="flex flex-col divide-y divide-line">
            {group.rows.map((row) => (
              <li key={row.run_id} data-run={row.run_id} className="flex flex-col gap-0.5 py-2">
                <p className="break-words">
                  <span className="mr-2 text-xs text-muted tabular-nums">{row.time}</span>
                  <ItemLink row={row} />
                  <span className="text-muted">{` · ${heapName(row, me)}`}</span>
                </p>
                <p className="text-xs text-muted">{row.reached_label ? `reached: ${row.reached_label}` : "reached"}</p>
                <p className="line-clamp-2 text-ink-soft">{row.result}</p>
                {row.links.length > 0 && (
                  <p className="flex flex-wrap gap-x-3 text-xs">
                    {row.links.map((link) => (
                      <a
                        key={link.url}
                        href={link.url}
                        target="_blank"
                        rel="noreferrer"
                        className="break-all text-accent-ink underline underline-offset-2 pointer-coarse:py-3"
                      >
                        {link.pull_request ? `↗ ${link.label}` : link.label}
                      </a>
                    ))}
                  </p>
                )}
              </li>
            ))}
          </ul>
        </div>
      ))}
      {hasMore ? (
        <button
          type="button"
          disabled={loading}
          onClick={onMore}
          className="min-h-11 self-start rounded-lg border border-line-strong px-4 text-sm outline-none hover:border-muted focus-visible:outline-2 focus-visible:outline-accent disabled:opacity-50"
        >
          Load more
        </button>
      ) : (
        <p className="text-[13px] text-muted">That's the last 30 days. Older runs are on their items.</p>
      )}
    </section>
  );
}

const heapsIn = (count: number) => (count === 0 ? "no heaps" : count === 1 ? "1 heap" : `${count} heaps`);

/**
 * My agent's heaps: the heaps the person's agent takes work from, with how many items it holds in each, Add a heap and
 * Remove. Folded on every visit. Taking out a heap where the agent holds items asks first, naming what is taken back.
 */
function AgentHeapsSection({ me }: { me: Me }) {
  const heaps = useAgentHeaps();
  const add = useAddAgentHeap();
  const setToast = useToast();
  const focusAfterRender = useFocusAfterRender();
  const [folded, setFolded] = useState(true);
  const heading = useRef<HTMLButtonElement>(null);
  const set = heaps.data?.heaps;
  const failed = (error: Error) =>
    setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });

  const addable = me.teams.map((team) => ({
    team,
    heaps: team.heaps.filter((heap) => !heap.archived && !set?.some((taken) => taken.id === heap.id)),
  }));
  const addableTeams = addable.filter(({ heaps }) => heaps.length > 0);
  const put = (heap: HeapRef) => add.mutateAsync(heap).then(undefined, failed);

  return (
    <section aria-label="My agent's heaps" className="flex flex-col gap-1">
      <h2 className="text-base font-semibold">
        <button
          ref={heading}
          type="button"
          aria-expanded={!folded}
          onClick={() => setFolded(!folded)}
          className="-ml-1 flex min-h-11 items-center gap-1.5 rounded-lg px-1 outline-none focus-visible:outline-2 focus-visible:outline-accent"
        >
          <ChevronDown aria-hidden="true" className={`size-4 text-ink-soft ${folded ? "-rotate-90" : ""}`} />
          {set ? `My agent works in ${heapsIn(set.length)}` : "My agent's heaps"}
        </button>
      </h2>
      {!folded &&
        (heaps.isPending ? (
          <p className="text-muted">Loading…</p>
        ) : !set ? (
          <>
            <p role="alert" className="text-overdue-ink">
              {heaps.error?.message}
            </p>
            <RequestId error={heaps.error} />
          </>
        ) : (
          <>
            {set.length === 0 ? (
              <div>
                <p>Your agent takes no work yet. Add a heap, then start a loop in a terminal:</p>
                <pre className="mt-2 w-fit rounded-lg border border-line bg-sunken px-3 py-2 text-left font-mono text-[13px]">
                  upheap work run
                </pre>
              </div>
            ) : (
              <ul className="flex flex-col divide-y divide-line">
                {set.map((heap) => (
                  <AgentHeapRow
                    key={heap.id}
                    me={me}
                    agentHeap={heap}
                    onRemoved={() => focusAfterRender(() => heading.current)}
                    onUndo={put}
                  />
                ))}
              </ul>
            )}
            {addableTeams.length > 0 && (
              <MenuTrigger>
                <Button
                  isPending={add.isPending}
                  className={`${compactButtonClass.bordered} self-start outline-none data-[focus-visible]:outline-2 data-[focus-visible]:outline-accent`}
                >
                  <Saving pending={add.isPending} />
                  <Plus aria-hidden="true" className="size-4" />
                  Add a heap
                </Button>
                <MenuPopover placement="bottom start">
                  <Menu aria-label="Add a heap" className="outline-none">
                    {me.teams.length > 1
                      ? addableTeams.map(({ team, heaps: choices }) => (
                          <MenuSection key={team.id} aria-label={teamName(team, me)}>
                            <MenuHeading>{teamName(team, me)}</MenuHeading>
                            {choices.map((heap) => (
                              <MenuEntry
                                key={heap.id}
                                id={heap.id}
                                onAction={() => void put({ team: team.slug, heap: heap.slug })}
                              >
                                {heap.name}
                              </MenuEntry>
                            ))}
                          </MenuSection>
                        ))
                      : addableTeams.flatMap(({ team, heaps: choices }) =>
                          choices.map((heap) => (
                            <MenuEntry
                              key={heap.id}
                              id={heap.id}
                              onAction={() => void put({ team: team.slug, heap: heap.slug })}
                            >
                              {heap.name}
                            </MenuEntry>
                          )),
                        )}
                  </Menu>
                </MenuPopover>
              </MenuTrigger>
            )}
          </>
        ))}
    </section>
  );
}

/** What taking the heap out would take back and wait for, as the confirm says it: "Taken back now (2): A, B." */
function confirmQuestion(name: string, preview: AgentHeapChange) {
  const group = (label: string, items: AgentHeapChange["taken_back"]) =>
    items && items.length > 0 ? ` ${label} (${items.length}): ${items.map((item) => item.title).join(", ")}.` : "";
  return `Remove ${name} from your agent's heaps?${group("Taken back now", preview.taken_back)}${group("Finishes its run first", preview.finishing)}`;
}

/** One heap of the set: its name, what the agent holds there, and Remove. */
function AgentHeapRow({
  me,
  agentHeap,
  onRemoved,
  onUndo,
}: {
  me: Me;
  agentHeap: AgentHeap;
  /** Runs once the row is gone, for the caller that moves focus on. */
  onRemoved: () => void;
  onUndo: (heap: HeapRef) => Promise<unknown>;
}) {
  const remove = useRemoveAgentHeap();
  const setToast = useToast();
  const { confirming, ask, cancel, buttonRef } = useConfirmation();
  const [preview, setPreview] = useState<AgentHeapChange | null>(null);
  const heap: HeapRef = { team: agentHeap.team_slug, heap: agentHeap.slug };
  // A personal heap goes without its team, whose stored name is the person's (as the page's other rows name a heap).
  const team = me.teams.length > 1 ? titleTeam(me, heap) : undefined;
  const label = team ? `${agentHeap.name} · ${team}` : agentHeap.name;
  const failed = (error: Error) =>
    setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });
  const out = (undo?: () => void) => {
    setToast({ message: `${agentHeap.name} is out of your agent's heaps.`, ...(undo && { undo }) });
    onRemoved();
  };

  const press = () =>
    remove.mutateAsync({ heap, takeBack: false }).then((answer) => {
      if (!answer.changed && ((answer.taken_back ?? []).length > 0 || (answer.finishing ?? []).length > 0)) {
        setPreview(answer);
        ask();
      } else out(() => void onUndo(heap));
    }, failed);
  const confirm = () => remove.mutateAsync({ heap, takeBack: true }).then(() => out(), failed);

  return (
    <li data-heap={agentHeap.id} className="flex flex-col gap-2 py-2">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <span className="min-w-0 break-words">{label}</span>
        <span className="flex items-center gap-3">
          <span className="text-xs text-muted tabular-nums">{agentHeap.held} held</span>
          <Button
            ref={buttonRef}
            isPending={remove.isPending && !confirming}
            isDisabled={remove.isPending}
            aria-label={`Remove ${agentHeap.name}`}
            onPress={press}
            className={`${compactButtonClass.bordered} outline-none data-[focus-visible]:outline-2 data-[focus-visible]:outline-accent`}
          >
            <Saving pending={remove.isPending && !confirming} />
            Remove
          </Button>
        </span>
      </div>
      {confirming && preview && (
        <InlineConfirm
          question={confirmQuestion(agentHeap.name, preview)}
          confirmLabel="Remove"
          pending={remove.isPending}
          error={null}
          onConfirm={() => void confirm()}
          onCancel={cancel}
        />
      )}
    </li>
  );
}
