import { Link } from "@tanstack/react-router";
import { ChevronDown, Plus } from "lucide-react";
import { useRef, useState, type RefObject } from "react";
import { Button, Menu, MenuSection, MenuTrigger } from "react-aria-components";

import { requestIdOf, type HeapRef } from "../api/client";
import type { Agent, AgentHeap, AgentHeapChange, AgentLimit, Me, ResultRow } from "../api/schema";
import {
  useAddAgentHeap,
  useAgentHeaps,
  useAgents,
  useRemoveAgent,
  useRemoveAgentHeap,
} from "../api/queries/agentHeaps";
import { useMe, useResults } from "../api/queries/me";
import { compactButtonClass } from "../components/buttons";
import { InlineConfirm } from "../components/InlineConfirm";
import { itemProblem } from "../components/itemProblems";
import { MenuEntry, MenuHeading, MenuPopover } from "../components/Menu";
import { RequestId } from "../components/RequestId";
import { Saving } from "../components/Saving";
import { teamName, titleTeam } from "../components/teamName";
import { useToast } from "../components/UndoToast";
import { useConfirmation } from "../components/useConfirmation";
import { useFocusAfterRender } from "../components/useFocusAfterRender";

const heapOf = (row: { heap: { team_slug: string; slug: string } }): HeapRef => ({
  team: row.heap.team_slug,
  heap: row.heap.slug,
});

/** "Rotate the certs" link: opens the item over the page, and closing it comes back here. */
function ItemLink({
  row,
}: {
  row: { heap: { team_slug: string; slug: string }; item: { key: string; title: string } };
}) {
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
function heapName(row: ResultRow, me: Me): string {
  const team = me.teams.length > 1 ? titleTeam(me, heapOf(row)) : undefined;
  return team ? `${row.heap.name} · ${team}` : row.heap.name;
}

/**
 * What agents finished across the person's heaps (ux.md, Agents): where agents take work from, the Default heaps and a
 * section for each agent, folded at first, then the history of the runs that ended as reached, by day.
 */
export function AgentsPage() {
  const { data: me } = useMe();
  const results = useResults();
  const agents = useAgents();
  const defaultHeading = useRef<HTMLButtonElement>(null);
  const focusAfterRender = useFocusAfterRender();
  if (!me) return null;

  const list = agents.data?.agents ?? [];
  const withoutOwn = list.filter((agent) => agent.heaps.length === 0).map((agent) => agent.name);
  const hasAgents = list.length > 0;

  const rows = results.data?.pages.flatMap((page) => page.rows) ?? [];
  const pending = results.isPending;
  const failed = results.data === undefined;

  return (
    <main className="flex flex-col gap-3.5 text-sm max-sm:text-[15px]">
      <div className="mt-6 flex flex-col gap-1">
        <h1 className="text-[22px] font-semibold tracking-[-0.015em]">Agents</h1>
        <p className="text-[13px] text-ink-soft max-sm:text-sm">What agents finished, across your heaps.</p>
      </div>
      {hasAgents && <h2 className="text-base font-semibold">Where agents take work from</h2>}
      <HeapSetSection
        me={me}
        level={hasAgents ? 3 : 2}
        hasAgents={hasAgents}
        withoutOwn={withoutOwn}
        headingRef={defaultHeading}
      />
      {list.map((agent) => (
        <HeapSetSection
          key={agent.id}
          me={me}
          agent={agent}
          level={3}
          onAgentRemoved={() => focusAfterRender(() => defaultHeading.current)}
        />
      ))}
      {agents.isError && (
        <div>
          <p role="alert" className="text-overdue-ink">
            {agents.error.message}
          </p>
          <RequestId error={agents.error} />
        </div>
      )}
      {pending ? (
        <p className="py-16 text-center text-muted">Loading…</p>
      ) : failed ? (
        <>
          <p role="alert" className="py-16 text-center text-overdue-ink">
            {results.error?.message}
          </p>
          <RequestId error={results.error} className="justify-center" />
        </>
      ) : rows.length === 0 ? (
        <div className="py-16 text-center">
          <p>No agent has finished anything yet.</p>
          <p className="mt-1 text-[13px] text-muted">Start one in a terminal:</p>
          <pre className="mx-auto mt-2 w-fit rounded-lg border border-line bg-sunken px-3 py-2 text-left font-mono text-[13px]">
            upheap work run
          </pre>
        </div>
      ) : (
        <HistorySection
          me={me}
          rows={rows}
          hasMore={results.hasNextPage}
          loading={results.isFetchingNextPage}
          onMore={() => void results.fetchNextPage()}
        />
      )}
    </main>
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

const ownHeaps = (count: number) => (count === 1 ? "1 heap of its own" : `${count} heaps of its own`);

/** The Add a heap menu: the active heaps of the person's teams that are not in `taken`, grouped by team when there is more than one. */
function AddHeapMenu({
  me,
  taken,
  warning,
  pending,
  onPick,
}: {
  me: Me;
  taken: AgentHeap[];
  /** A line at the top of the menu that says something and can't be picked. */
  warning?: string | undefined;
  pending: boolean;
  onPick: (heap: HeapRef) => void;
}) {
  const addable = me.teams
    .map((team) => ({
      team,
      heaps: team.heaps.filter((heap) => !heap.archived && !taken.some((each) => each.id === heap.id)),
    }))
    .filter(({ heaps }) => heaps.length > 0);
  if (addable.length === 0) return null;

  const entry = (team: { slug: string }, heap: { id: string; slug: string; name: string }) => (
    <MenuEntry key={heap.id} id={heap.id} onAction={() => onPick({ team: team.slug, heap: heap.slug })}>
      {heap.name}
    </MenuEntry>
  );

  return (
    <MenuTrigger>
      <Button
        isPending={pending}
        className={`${compactButtonClass.bordered} self-start outline-none data-[focus-visible]:outline-2 data-[focus-visible]:outline-accent`}
      >
        <Saving pending={pending} />
        <Plus aria-hidden="true" className="size-4" />
        Add a heap
      </Button>
      <MenuPopover placement="bottom start">
        <Menu aria-label="Add a heap" className="outline-none">
          {warning && (
            <MenuEntry id="own-only" isDisabled>
              {warning}
            </MenuEntry>
          )}
          {me.teams.length > 1
            ? addable.map(({ team, heaps }) => (
                <MenuSection key={team.id} aria-label={teamName(team, me)}>
                  <MenuHeading>{teamName(team, me)}</MenuHeading>
                  {heaps.map((heap) => entry(team, heap))}
                </MenuSection>
              ))
            : addable.flatMap(({ team, heaps }) => heaps.map((heap) => entry(team, heap)))}
        </Menu>
      </MenuPopover>
    </MenuTrigger>
  );
}

/**
 * One set of heaps agents take work from (ux.md, Agents): the Default heaps, or with `agent` that agent's own heaps.
 * Each heap is a row with how many items agents hold there and Remove, with Add a heap below; an agent's section also
 * has Remove agent. Folded on every visit. Taking out a heap where items are held asks first, naming what is taken
 * back.
 */
function HeapSetSection({
  me,
  agent,
  level,
  hasAgents = false,
  withoutOwn = [],
  headingRef,
  onAgentRemoved,
}: {
  me: Me;
  /** Undefined for the Default heaps. */
  agent?: Agent;
  /** The heading's level: 2 when no group heading is above it. */
  level: 2 | 3;
  /** Whether the person has any agents; read by the Default heaps only. */
  hasAgents?: boolean;
  /** The names of the agents with no heaps of their own, who take from the Default heaps; read by them only. */
  withoutOwn?: string[];
  /** The heading's button, for the page to send focus to. */
  headingRef?: RefObject<HTMLButtonElement | null>;
  /** Runs once the agent is removed, for the page that moves focus on. */
  onAgentRemoved?: () => void;
}) {
  const defaults = useAgentHeaps();
  const add = useAddAgentHeap();
  const setToast = useToast();
  const focusAfterRender = useFocusAfterRender();
  const [folded, setFolded] = useState(true);
  const ownRef = useRef<HTMLButtonElement>(null);
  const heading = headingRef ?? ownRef;
  const set = agent ? agent.heaps : defaults.data?.heaps;
  const Heading = level === 2 ? "h2" : "h3";
  const failed = (error: Error) =>
    setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });

  const put = (heap: HeapRef) => add.mutateAsync({ heap, agent: agent?.name }).then(undefined, failed);
  const name = agent?.name ?? "Default heaps";
  const title = agent
    ? `${agent.name} · ${set?.length ? ownHeaps(set.length) : "takes from Default heaps"}`
    : set
      ? `Default heaps · ${set.length}`
      : "Default heaps";
  const rows = set && set.length > 0 && (
    <ul className="flex flex-col divide-y divide-line">
      {set.map((heap) => (
        <AgentHeapRow
          key={heap.id}
          me={me}
          agentHeap={heap}
          agent={agent?.name}
          onlyOwn={agent !== undefined && set.length === 1}
          onRemoved={() => focusAfterRender(() => heading.current)}
          onUndo={put}
        />
      ))}
    </ul>
  );

  return (
    <section aria-label={name} className="flex flex-col gap-1">
      <Heading className="flex flex-wrap items-center gap-x-3 text-base font-semibold">
        <button
          ref={heading}
          type="button"
          aria-expanded={!folded}
          onClick={() => setFolded(!folded)}
          className="-ml-1 flex min-h-11 items-center gap-1.5 rounded-lg px-1 outline-none focus-visible:outline-2 focus-visible:outline-accent"
        >
          <ChevronDown aria-hidden="true" className={`size-4 text-ink-soft ${folded ? "-rotate-90" : ""}`} />
          {title}
        </button>
        {!agent && hasAgents && (
          <span className="text-[13px] font-normal text-muted max-sm:hidden">
            taken by agents without heaps of their own
          </span>
        )}
        {agent && (agent.last_claim_label || (agent.last_limit && !agent.last_limit.held)) && (
          <span className="text-[13px] font-normal text-muted max-sm:-mt-2 max-sm:basis-full">
            {[
              agent.last_claim_label && `claimed ${agent.last_claim_label}`,
              agent.last_limit && !agent.last_limit.held && `hit the limit ${agent.last_limit.ago_label}`,
            ]
              .filter(Boolean)
              .join(" · ")}
          </span>
        )}
      </Heading>
      {agent?.last_limit?.held && <HeldLine limit={agent.last_limit} />}
      {!folded &&
        (agent ? (
          <>
            {agent.last_limit && !agent.last_limit.held && <LastLimitLine limit={agent.last_limit} />}
            {rows || <p>No heaps of its own: it takes from Default heaps.</p>}
            <div className="flex flex-wrap items-start justify-between gap-2 max-sm:flex-col">
              <AddHeapMenu
                me={me}
                taken={agent.heaps}
                warning={
                  agent.heaps.length === 0
                    ? `${agent.name} will take only from the heaps you add here, not from Default heaps.`
                    : undefined
                }
                pending={add.isPending}
                onPick={(heap) => void put(heap)}
              />
              <RemoveAgent agent={agent} onRemoved={() => onAgentRemoved?.()} />
            </div>
          </>
        ) : defaults.isPending ? (
          <p className="text-muted">Loading…</p>
        ) : !set ? (
          <>
            <p role="alert" className="text-overdue-ink">
              {defaults.error?.message}
            </p>
            <RequestId error={defaults.error} />
          </>
        ) : (
          <>
            {withoutOwn.length > 0 && (
              <p>Agents without heaps of their own take from these: {withoutOwn.join(", ")}.</p>
            )}
            {rows || (
              <div>
                <p>Agents without heaps of their own take no work yet. Add a heap, then start a loop in a terminal:</p>
                <pre className="mt-2 w-fit rounded-lg border border-line bg-sunken px-3 py-2 text-left font-mono text-[13px]">
                  upheap work run
                </pre>
              </div>
            )}
            <AddHeapMenu me={me} taken={set} pending={add.isPending} onPick={(heap) => void put(heap)} />
          </>
        ))}
    </section>
  );
}

/** The item a limited run stopped on, as a link, when the person can still see it. */
function limitItem(limit: AgentLimit) {
  return limit.item && limit.heap ? { item: limit.item, heap: limit.heap } : undefined;
}

/**
 * While the usage limit holds the agent (ux.md, Agents): "Held by the 5-hour usage limit until 17:40 · stopped on Rotate
 * the certs", in amber under the heading, folded or not, since it is why the agent looks idle.
 */
function HeldLine({ limit }: { limit: AgentLimit }) {
  const row = limitItem(limit);
  return (
    <p className="flex w-fit items-baseline gap-1.5 rounded-lg border border-accent/40 bg-accent-soft px-2.5 py-1.5 text-[13px] text-accent-ink sm:ml-[22px] max-sm:w-full max-sm:text-sm">
      <span aria-hidden="true" className="size-[7px] flex-none -translate-y-px rounded-full bg-accent" />
      <span className="min-w-0 break-words">
        Held by the {limit.window_label} until {limit.resets_label}
        {row && (
          <>
            {" · stopped on "}
            <ItemLink row={row} />
          </>
        )}
      </span>
    </p>
  );
}

/** When the agent last hit the usage limit, once the hold is over: "Last hit the 5-hour usage limit yesterday at 09:12, on Rotate the certs." */
function LastLimitLine({ limit }: { limit: AgentLimit }) {
  const row = limitItem(limit);
  return (
    <p className="break-words text-[13px] text-ink-soft max-sm:text-sm">
      Last hit the {limit.window_label} {limit.at_label}
      {row ? (
        <>
          {", on "}
          <ItemLink row={row} />.
        </>
      ) : (
        "."
      )}
    </p>
  );
}

/** What taking the heap out would take back and wait for, as the confirm says it: "Taken back now (2): A, B." */
const heldGroups = (preview: AgentHeapChange) => {
  const group = (label: string, items: AgentHeapChange["taken_back"]) =>
    items && items.length > 0 ? ` ${label} (${items.length}): ${items.map((item) => item.title).join(", ")}.` : "";
  return `${group("Taken back now", preview.taken_back)}${group("Finishes its run first", preview.finishing)}`;
};

/** One heap of the set: its name, what agents hold there, and Remove. */
function AgentHeapRow({
  me,
  agentHeap,
  agent,
  onlyOwn,
  onRemoved,
  onUndo,
}: {
  me: Me;
  agentHeap: AgentHeap;
  /** The agent whose own heaps these are; undefined for the Default heaps. */
  agent?: string | undefined;
  /** The agent's last own heap: taking it out puts the agent back on the Default heaps. */
  onlyOwn: boolean;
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
  const setName = agent ? `${agent}'s heaps` : "Default heaps";
  const failed = (error: Error) =>
    setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });
  const out = (undo?: () => void) => {
    setToast({
      message:
        agent && onlyOwn ? `${agent} takes from Default heaps again.` : `${agentHeap.name} is out of ${setName}.`,
      ...(undo && { undo }),
    });
    onRemoved();
  };

  const press = () =>
    remove.mutateAsync({ heap, agent, takeBack: false }).then((answer) => {
      if (!answer.changed && ((answer.taken_back ?? []).length > 0 || (answer.finishing ?? []).length > 0)) {
        setPreview(answer);
        ask();
      } else out(() => void onUndo(heap));
    }, failed);
  const confirm = () => remove.mutateAsync({ heap, agent, takeBack: true }).then(() => out(), failed);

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
          question={`Remove ${agentHeap.name} from ${setName}?${heldGroups(preview)}`}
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

/**
 * Remove agent: asks first with no request, then removes it. When the server says the agent holds items, the confirm
 * stays open and names what is taken back now and what finishes its run first, and confirming again takes them back.
 */
function RemoveAgent({ agent, onRemoved }: { agent: Agent; onRemoved: () => void }) {
  const remove = useRemoveAgent();
  const setToast = useToast();
  const { confirming, ask, cancel, buttonRef } = useConfirmation();
  const [preview, setPreview] = useState<AgentHeapChange | null>(null);
  const failed = (error: Error) =>
    setToast({ message: itemProblem(error), error: true, requestId: requestIdOf(error) });

  const question = `Remove ${agent.name}? Its own heaps go with it.${preview ? heldGroups(preview) : ""} If a loop on ${agent.name} claims again, ${agent.name} comes back with no heaps of its own.`;
  const confirm = () =>
    remove.mutateAsync({ agent: agent.name, takeBack: preview !== null }).then((answer) => {
      if (!answer.changed) return setPreview(answer);
      setToast({ message: `${agent.name} is removed.` });
      onRemoved();
    }, failed);

  return (
    <>
      <Button
        ref={buttonRef}
        // Each press asks afresh: a preview from an earlier, cancelled confirm may no longer hold.
        onPress={() => {
          setPreview(null);
          ask();
        }}
        className={`${compactButtonClass.bordered} ml-auto outline-none data-[focus-visible]:outline-2 data-[focus-visible]:outline-accent max-sm:ml-0`}
      >
        Remove agent
      </Button>
      {confirming && (
        <div className="basis-full">
          <InlineConfirm
            question={question}
            confirmLabel="Remove agent"
            pending={remove.isPending}
            error={null}
            onConfirm={() => void confirm()}
            onCancel={cancel}
          />
        </div>
      )}
    </>
  );
}
