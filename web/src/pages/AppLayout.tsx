// The app shell at each width (ux.md, Layout): a sidebar on a wide screen, a rail on a tablet, and on a
// phone the heap name at the top with tabs at the bottom. Each part shows at its own widths through CSS alone, so
// the layout never waits for script to measure the screen.
import {
  Link,
  Outlet,
  useCanGoBack,
  useMatch,
  useParams,
  useRouter,
  useRouterState,
  useSearch,
  type LinkProps,
} from "@tanstack/react-router";
import {
  Activity,
  Bot,
  Building2,
  ChartColumn,
  ChevronDown,
  ChevronLeft,
  ChevronsUpDown,
  CircleCheck,
  Ellipsis,
  Inbox,
  Layers,
  List,
  Plus,
  Search,
  Settings,
  Shield,
  User,
  Users,
  type LucideIcon,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import type { HeapRef } from "../api/client";
import type { Me } from "../api/schema";
import { useHeap } from "../api/queries/heaps";
import { useMe, usePolledMe, useWaiting } from "../api/queries/me";
import { archivedParent, useArchiveHeap } from "../components/archiveHeap";
import { AddItemDialog, OVERLAY } from "../components/AddItem";
import { FindPalette } from "../components/FindPalette";
import { Kbd, MAC, WIDE_HINT } from "../components/Kbd";
import { KeysHelp } from "../components/KeysHelp";
import { ConnectionBanner } from "../components/ConnectionBanner";
import { readRecentHeaps, recordRecentHeap } from "../components/heapSwitcherStorage";
import { acrossLabel, useAcrossHeaps } from "../components/acrossHeaps";
import { HeapContextLink } from "../components/HeapContextLink";
import { HeapPath } from "../components/HeapPath";
import { HeapSwitcher, openItemCount } from "../components/HeapSwitcher";
import { useListSearch, ListSearchProvider } from "../components/listSearch";
import { Logo } from "../components/Logo";
import { NotificationsBell } from "../components/NotificationsBell";
import { useKeyboardInset, usePhoneTabsHeight } from "../components/media";
import { ProblemText } from "../components/ProblemText";
import { Sheet, sheetRowClass } from "../components/Sheet";
import { teamName, titleTeam } from "../components/teamName";
import { ToastProvider, useToast } from "../components/UndoToast";
import { useSelectMode } from "../components/useSelectMode";
import { Saving } from "../components/Saving";

export function AppLayout() {
  const { data: me } = usePolledMe();
  useKeyboardInset();
  const { team, heap } = useParams({ strict: false });
  const heapRef = team !== undefined && heap !== undefined ? { team, heap } : undefined;
  // The heap's list, also with an item open over it.
  const onList = useMatch({ from: "/app/teams/$team/heaps/$heap", shouldThrow: false }) !== undefined;
  // The heap on screen counts as opened once per visit, for the switcher's Recent.
  // Pages with no heap in their address keep the heap opened last, where Waiting for me, Agents, All items and Data need the heap's
  // views.
  const onWaiting = useMatch({ from: "/app/waiting", shouldThrow: false }) !== undefined;
  const onAgents = useMatch({ from: "/app/agents", shouldThrow: false }) !== undefined;
  const onData = useMatch({ from: "/app/teams/$team/data", shouldThrow: false }) !== undefined;
  const across = useAcrossHeaps();
  const onAll = across?.view === "open";
  const shellHeap =
    heapRef ?? ((onWaiting || onAgents || across || onData) && me ? keptHeap(me, across?.team) : undefined);
  const heapId = me?.teams.find((t) => t.slug === heapRef?.team)?.heaps.find((h) => h.slug === heapRef?.heap)?.id;
  useEffect(() => {
    if (heapId !== undefined) recordRecentHeap(heapId);
  }, [heapId]);

  // The keys that work anywhere in the app (ux.md, Keyboard): `?` shows them all, and ⌘K opens Find.
  const [helpOpen, setHelpOpen] = useState(false);
  // Find is a history entry, `state.finding`, so Back closes it, as it leaves select mode. Going somewhere from it
  // replaces the entry, and closing it goes back.
  const router = useRouter();
  const findOpen = useRouterState({ select: (state) => state.location.state.finding === true });
  // The browser's history, not `router.state`, which only catches up once the route has loaded: a second tap before then
  // must not push a second entry, and a close right after going somewhere from Find must not go back past it.
  const openFind = useCallback(() => {
    if (router.history.location.state.finding) return;
    void router.navigate({
      to: ".",
      search: (prev: object) => prev,
      state: (prev) => ({ ...prev, finding: true }),
      resetScroll: false,
    });
  }, [router]);
  // Back is asynchronous: a second close before it lands (Escape heard by the field and the modal) must not go back
  // past the page.
  const leavingFind = useRef(false);
  useEffect(() => {
    leavingFind.current = false;
  }, [findOpen]);
  const closeFind = () => {
    if (leavingFind.current || !router.history.location.state.finding) return;
    leavingFind.current = true;
    router.history.back();
  };
  const [addingFrom, setAddingFrom] = useState<{ heap: HeapRef; title: string } | null>(null);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      // ⌘K (Ctrl K off a Mac) works in fields too, and not over another dialog, the palette itself included.
      if ((MAC ? event.metaKey : event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        if (!document.querySelector(OVERLAY)) openFind();
        return;
      }
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable]")) return;
      if (event.key === "?") {
        event.preventDefault();
        setHelpOpen(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [openFind]);

  return (
    // On a wide screen the shell is one centred block, at most the sidebar plus the content column plus the item
    // pane wide (15rem + 48rem + 26rem + padding), whether or not an item is open, so opening or closing one never
    // moves the sidebar or the list's left edge. Every page fills the room next to the sidebar, so the content's
    // edges stay put from one page to the next, and an open item pane (`data-item-pane`) takes the right-hand part
    // and padding, so the list narrows from the right. The left half behind the block takes the sidebar's colour, so
    // the sidebar reaches the edge of the screen.
    <ToastProvider>
      <NoticeLine />
      <ConnectionBanner />
      <ListSearchProvider listKey={onList && heapRef ? `${heapRef.team}/${heapRef.heap}` : onAll ? "all" : undefined}>
        <div className="lg:bg-[linear-gradient(to_right,var(--sunken)_50%,var(--canvas)_50%)]">
          <div className="min-h-dvh sm:flex lg:mx-auto lg:max-w-[92rem]">
            {me && <Sidebar me={me} heapRef={shellHeap} onFind={openFind} />}
            {/* A page with the hint bar (`data-hint-bar`, wide screens with a mouse) fills the column's height, so the
                bar ends at the window's bottom however short the page is; the page keeps its own room at the bottom. */}
            <div className="min-w-0 flex-1 bg-canvas lg:pointer-fine:has-[[data-hint-bar]]:flex lg:pointer-fine:has-[[data-hint-bar]]:flex-col">
              {me && <PhoneTopBar me={me} heapRef={shellHeap} onFind={openFind} />}
              {/* On a phone, room at the bottom for the tabs. */}
              <div className="mx-auto max-w-3xl px-4 pb-[calc(6rem+env(safe-area-inset-bottom))] sm:px-6 sm:pb-24 lg:mx-0 lg:max-w-none lg:has-[[data-item-pane]]:pr-0 lg:pointer-fine:has-[[data-hint-bar]]:flex lg:pointer-fine:has-[[data-hint-bar]]:flex-1 lg:pointer-fine:has-[[data-hint-bar]]:flex-col lg:pointer-fine:has-[[data-hint-bar]]:pb-0">
                {me && heapRef && <HeapPath me={me} heapRef={heapRef} />}
                {heapRef && <ArchivedNotice key={`${heapRef.team}/${heapRef.heap}`} heapRef={heapRef} />}
                <Outlet />
              </div>
            </div>
            {me && shellHeap && <PhoneTabs me={me} heapRef={shellHeap} />}
          </div>
        </div>
        {addingFrom && (
          <FindAdd heapRef={addingFrom.heap} title={addingFrom.title} onClose={() => setAddingFrom(null)} />
        )}
      </ListSearchProvider>
      <KeysHelp isOpen={helpOpen} onOpenChange={setHelpOpen} />
      {me && (
        <FindPalette
          isOpen={findOpen}
          onOpenChange={(open) => {
            if (!open) closeFind();
          }}
          me={me}
          shellHeap={shellHeap}
          onAdd={(heap, title) => setAddingFrom({ heap, title })}
        />
      )}
    </ToastProvider>
  );
}

/** The Add dialog the Find palette opens, starting from the list on screen, as the phone's Add does. */
function FindAdd({ heapRef, title, onClose }: { heapRef: HeapRef; title: string; onClose: () => void }) {
  const view = useSearch({ from: "/app/teams/$team/heaps/$heap", shouldThrow: false });
  const { search } = useListSearch();
  const onAll = useMatch({ from: "/app/all", shouldThrow: false }) !== undefined;
  return (
    <AddItemDialog heapRef={heapRef} view={view} search={search} acrossHeaps={onAll} title={title} onClose={onClose} />
  );
}

/**
 * The heap the shell keeps on a page without one in its address: the one opened last that is still there and active,
 * else the first active heap, else the first heap. With `team`, the heap is that team's, and there is none when the
 * team has no active heap.
 */
export function keptHeap(me: Me, team?: string): HeapRef | undefined {
  const entries = me.teams
    .filter((t) => team === undefined || t.slug === team)
    .flatMap((t) => t.heaps.map((heap) => ({ team: t, heap })));
  const kept =
    readRecentHeaps()
      .map((id) => entries.find((entry) => entry.heap.id === id && !entry.heap.archived))
      .find((entry) => entry !== undefined) ??
    entries.find((entry) => !entry.heap.archived) ??
    (team === undefined ? entries[0] : undefined);
  return kept && { team: kept.team.slug, heap: kept.heap.slug };
}

/**
 * The line a user lands with ("You joined Acme." from the invite page, "Password changed. You're signed in." from the
 * reset page; ux.md, Invite page and Reset page), shown once as a toast on the page they land on. The toast belongs to
 * the page it's shown on, so it goes on the next navigation. It is taken out of the history entry as it is shown,
 * since the browser keeps that across a reload.
 */
function NoticeLine() {
  const router = useRouter();
  const show = useToast();
  const notice = useRouterState({ select: (state) => state.location.state.notice });
  useEffect(() => {
    if (notice === undefined) return;
    show({ message: notice });
    void router.navigate({
      to: ".",
      params: true,
      search: true,
      hash: true,
      replace: true,
      state: (previous) => ({ ...previous, notice: undefined }),
    });
  }, [notice, show, router]);
  return null;
}

/**
 * The views of the pages across heaps (ux.md, All items), where the sidebar and the phone's tabs show them in place of
 * a heap's: the open list, the closed items and the activity, of every heap or of `team`'s.
 */
function acrossViews(team: string | undefined) {
  const search = team === undefined ? {} : { team };
  return {
    // Active with an item open over the list too, which is in the search.
    open: { to: "/all", search, activeOptions: { exact: true, includeSearch: false } },
    closed: { to: "/all/closed", search, activeOptions: { includeSearch: false } },
    activity: { to: "/all/activity", search, activeOptions: { includeSearch: false } },
  } as const;
}

/** Where the shell's links go, for the signed-in user, the heap on screen and the team in the URL. */
function useShellLinks(me: Me, heapRef: HeapRef | undefined) {
  const { team: teamSlug } = useParams({ strict: false });
  const heapTeam = me.teams.find((team) => team.slug === heapRef?.team);
  const urlTeam = me.teams.find((team) => team.slug === teamSlug);
  return {
    heap: heapTeam?.heaps.find((heap) => heap.slug === heapRef?.heap),
    team: !urlTeam ? undefined : { slug: urlTeam.slug, label: teamName(urlTeam, me) },
    teams: { to: "/teams", label: "Teams" } as const,
  };
}

// The shared look of a navigation entry: icon over a short label in the rail, icon beside the label in the sidebar,
// and at least 44 px tall everywhere. Links get `data-status="active"` from the router. The active entry is an amber
// pill, as the selected row of the list is amber: a surface-coloured fill vanished on the phone's tabs, which are the
// surface, and barely showed on the dark sidebar. A tint of the accent rather than `accent-soft`, which is too close to
// white to show on the tabs and the sidebar in light mode. Hovering it keeps the pill, so hover and active stay apart.
const navItemClass =
  "flex min-h-11 flex-col items-center justify-center gap-1 rounded-xl py-1.5 text-[11px] font-medium text-ink-soft hover:bg-line/60 hover:text-ink data-[status=active]:bg-accent/20 data-[status=active]:text-accent-ink data-[status=active]:hover:bg-accent/20 data-[status=active]:hover:text-accent-ink lg:flex-row lg:justify-start lg:gap-3 lg:px-3 lg:text-sm";

/**
 * With `current`, the link shows as active also where the router wouldn't say so. `count`, such as the heap's open
 * items, shows on its right in the sidebar only; it stays out of the link's name, which is the view's.
 */
function NavLink({
  icon: Icon,
  label,
  current,
  count,
  ...link
}: LinkProps & { icon: LucideIcon; label: ReactNode; current?: boolean; count?: number }) {
  return (
    <Link {...link} {...(current && { "data-status": "active", "aria-current": "page" })} className={navItemClass}>
      <Icon aria-hidden="true" className="size-5 shrink-0 lg:size-4" />
      <span className="max-w-full truncate">{label}</span>
      {count !== undefined && (
        <span aria-hidden="true" className="ml-auto hidden font-normal text-muted tabular-nums lg:inline">
          {count}
        </span>
      )}
    </Link>
  );
}

/**
 * Waiting for me, with the number of questions that wait: a badge on the icon in the rail and the tabs, and on the
 * right in the sidebar. The count is part of the link's name, and there is none at zero.
 */
function WaitingLink() {
  const count = useWaiting().data?.count ?? 0;
  return (
    <Link to="/waiting" className={`${navItemClass} relative`}>
      <Inbox aria-hidden="true" className="size-5 shrink-0 lg:size-4" />
      <span className="max-w-full truncate">
        <span className="lg:hidden">Waiting</span>
        <span className="max-lg:hidden">Waiting for me</span>
      </span>
      {count > 0 && (
        <span className="absolute top-0.5 left-1/2 ml-1 min-w-4 rounded-full bg-accent-ink px-1 text-center text-[10px] leading-4 font-semibold text-canvas tabular-nums lg:static lg:ml-auto lg:min-w-0 lg:bg-transparent lg:px-0 lg:text-sm lg:leading-normal lg:font-normal lg:text-muted">
          {count}
        </span>
      )}
    </Link>
  );
}

/** The heap's views, from both the sidebar and the phone's tabs. An open item sits over the open list. */
function heapViews(heapRef: HeapRef, itemOpen: boolean) {
  return {
    open: {
      to: "/teams/$team/heaps/$heap",
      params: heapRef,
      activeOptions: { exact: true, includeSearch: false },
      current: itemOpen,
      // With an item open, Open closes it, and the list under it keeps its place.
      resetScroll: !itemOpen,
    },
    closed: { to: "/teams/$team/heaps/$heap/closed", params: heapRef },
    activity: { to: "/teams/$team/heaps/$heap/activity", params: heapRef },
    // The team's data page, filtered to this heap; active on the page whatever it is filtered to.
    data: {
      to: "/teams/$team/data",
      params: { team: heapRef.team },
      search: { heap: heapRef.heap },
      activeOptions: { includeSearch: false },
    },
    // Active on each of its tabs too.
    settings: { to: "/teams/$team/heaps/$heap/settings", params: heapRef },
  } as const;
}

/** The sidebar on a wide screen, folded into a rail on a tablet; hidden on a phone. */
function Sidebar({ me, heapRef, onFind }: { me: Me; heapRef: HeapRef | undefined; onFind: () => void }) {
  const links = useShellLinks(me, heapRef);
  const { item: itemKey } = useParams({ strict: false });
  // On the pages across heaps no heap is the current one: the button reads as the switcher's row does, and the views
  // are those pages. The kept heap is only where Add goes.
  const across = useAcrossHeaps();
  const allLabel = across && acrossLabel(me, across.team);
  const all = across && acrossViews(across.team);
  const views = heapRef && !across && heapViews(heapRef, itemKey !== undefined);
  const heapTeam = me.teams.find((team) => team.slug === heapRef?.team);
  const railTeam = titleTeam(me, heapRef);

  return (
    <aside
      aria-label="Heaps and views"
      className="sticky top-0 hidden h-dvh w-20 shrink-0 flex-col gap-5 overflow-y-auto border-r border-line bg-sunken pt-[max(env(safe-area-inset-top),1rem)] pb-[max(env(safe-area-inset-bottom),1rem)] sm:flex sm:px-1.5 lg:w-60 lg:px-3"
    >
      <div className="hidden items-center gap-2 px-3 font-semibold tracking-tight lg:flex">
        <Logo className="size-5 text-accent" />
        Upheap
        <NotificationsBell
          placement="bottom start"
          iconClass="size-4"
          className="-my-1 -mr-2 ml-auto flex size-8 items-center justify-center rounded-lg font-normal text-ink-soft outline-none hover:bg-line/60 hover:text-ink"
        />
      </div>

      <div className="flex flex-col gap-1 lg:gap-0.5 lg:border-b lg:border-line lg:pb-4">
        <div className="lg:hidden">
          <NotificationsBell placement="end top" iconClass="size-5" label="Alerts" className={navItemClass} />
        </div>
        <button
          type="button"
          onClick={onFind}
          aria-keyshortcuts={MAC ? "Meta+K" : "Control+K"}
          className={`${navItemClass} outline-offset-2 focus-visible:outline-2 focus-visible:outline-accent`}
        >
          <Search aria-hidden="true" className="size-5 shrink-0 lg:size-4" />
          <span className="max-w-full truncate">Find</span>
          <Kbd className={`${WIDE_HINT} ml-auto`}>{MAC ? "⌘K" : "Ctrl K"}</Kbd>
        </button>
        <WaitingLink />
      </div>

      <div className="lg:hidden">
        <HeapSwitcher me={me} heapRef={heapRef} placement="end top">
          {(props) => (
            <button
              type="button"
              {...props}
              aria-label={`Switch heap${allLabel ? `: ${allLabel}` : links.heap ? `: ${links.heap.name}${railTeam ? ` · ${railTeam}` : ""}` : ""}`}
              className="mx-auto flex size-12 items-center justify-center rounded-2xl bg-ink text-lg font-semibold text-canvas outline-offset-2 focus-visible:outline-2 focus-visible:outline-accent"
            >
              {allLabel ? (
                <Layers aria-hidden="true" className="size-5" />
              ) : (
                (links.heap?.name ?? "Upheap").charAt(0).toUpperCase()
              )}
            </button>
          )}
        </HeapSwitcher>
      </div>

      <div className="hidden lg:block">
        <HeapSwitcher me={me} heapRef={heapRef} placement="bottom start">
          {(props) => (
            <button
              type="button"
              {...props}
              className="flex h-10 w-full items-center gap-2 rounded-[10px] border border-line-strong bg-surface px-3 text-left text-sm outline-offset-2 hover:border-muted focus-visible:outline-2 focus-visible:outline-accent"
            >
              {/* The name is what the button shows, after what it does. */}
              <span className="min-w-0 flex-1 truncate">
                <span className="sr-only">Switch heap: </span>
                {allLabel ? (
                  <span className="font-semibold text-ink">{allLabel}</span>
                ) : links.heap ? (
                  <>
                    <span className="font-semibold text-ink">{links.heap.name}</span>
                    {links.heap.archived && <span className="text-muted"> (archived)</span>}
                    {heapTeam && <span className="text-muted"> · {teamName(heapTeam, me)}</span>}
                  </>
                ) : (
                  <span className="text-ink-soft">Choose a heap</span>
                )}
              </span>
              <ChevronsUpDown aria-hidden="true" className="size-4 shrink-0 text-muted" />
            </button>
          )}
        </HeapSwitcher>
      </div>

      {all && (
        <nav aria-label="Heap views" className="flex flex-col gap-1 lg:gap-0.5">
          <NavLink {...all.open} icon={List} label="Open" count={openItemCount(me, across.team)} />
          <NavLink {...all.closed} icon={CircleCheck} label="Closed" />
          <NavLink {...all.activity} icon={Activity} label="Activity" />
        </nav>
      )}
      {views && (
        <nav aria-label="Heap views" className="flex flex-col gap-1 lg:gap-0.5">
          <NavLink {...views.open} icon={List} label="Open" count={links.heap?.open_count} />
          <NavLink {...views.closed} icon={CircleCheck} label="Closed" />
          <NavLink {...views.activity} icon={Activity} label="Activity" />
          <NavLink {...views.data} icon={ChartColumn} label="Data" />
          <NavLink {...views.settings} icon={Settings} label="Settings" />
        </nav>
      )}

      <div className="mt-auto flex flex-col gap-1 lg:gap-0.5">
        <NavLink to="/agents" icon={Bot} label="Agents" />
        {links.team && (
          <NavLink
            to="/teams/$team"
            params={{ team: links.team.slug }}
            // Not marked from the heap's own pages, which sit under the team's path.
            activeOptions={{ exact: true }}
            icon={Building2}
            label={links.team.label}
          />
        )}
        {me.operator && <NavLink to="/accounts" icon={Shield} label="Accounts" />}
        <NavLink {...links.teams} activeOptions={{ exact: true }} icon={Users} />
        <NavLink to="/account" icon={User} label="Account" />
      </div>
    </aside>
  );
}

/** The heap name on a phone, which switches heap, then on the list the heap's context, then Find and Select at the end. */
function PhoneTopBar({ me, heapRef, onFind }: { me: Me; heapRef: HeapRef | undefined; onFind: () => void }) {
  const { heap } = useShellLinks(me, heapRef);
  const team = titleTeam(me, heapRef);
  const across = useAcrossHeaps();
  const allLabel = across && acrossLabel(me, across.team);
  return (
    <header className="sticky top-0 z-10 flex items-center bg-canvas/95 px-4 pt-[max(env(safe-area-inset-top),0.5rem)] pb-1 backdrop-blur sm:hidden">
      {!heapRef && <PhoneBack me={me} />}
      <HeapSwitcher me={me} heapRef={heapRef}>
        {(props) => (
          <button
            type="button"
            {...props}
            aria-label={`Switch heap${allLabel ? `: ${allLabel}` : heap ? `: ${heap.name}${team ? ` · ${team}` : ""}` : ""}`}
            className="-ml-1 flex min-h-11 min-w-0 items-center gap-1.5 rounded-lg px-1 text-xl font-semibold tracking-tight outline-none focus-visible:outline-2 focus-visible:outline-accent"
          >
            <span className="truncate">
              {allLabel ?? heap?.name ?? "Upheap"}
              {!allLabel && heap && team && <span className="font-normal text-muted"> · {team}</span>}
            </span>
            <ChevronDown aria-hidden="true" className="size-5 shrink-0 text-ink-soft" />
          </button>
        )}
      </HeapSwitcher>
      {/* Only for a heap that is there, so a heap not found offers no link to its settings. */}
      {heap && <PhoneContextLink heapRef={heapRef} />}
      <div className="ml-auto flex shrink-0 items-center">
        <NotificationsBell
          placement="bottom end"
          iconClass="size-5"
          className="flex size-11 items-center justify-center rounded-lg text-ink-soft"
        />
        <button
          type="button"
          onClick={onFind}
          aria-label="Find in all heaps"
          className="flex size-11 items-center justify-center rounded-lg text-ink-soft outline-none focus-visible:outline-2 focus-visible:outline-accent"
        >
          <Search aria-hidden="true" className="size-5" />
        </button>
        <PhoneSelect heapRef={heapRef} />
      </div>
    </header>
  );
}

/**
 * Back, at the left of the phone's top bar on a page with no heap in the shell, which has no tabs to go on from
 * (ux.md, Layout): the page before it, or the heap the shell would keep when the tab opened on this page. None when
 * there is neither, for an account with no heap.
 */
function PhoneBack({ me }: { me: Me }) {
  const router = useRouter();
  const canGoBack = useCanGoBack();
  const kept = keptHeap(me);
  if (!canGoBack && !kept) return null;
  return (
    <button
      type="button"
      aria-label="Back"
      onClick={() => {
        if (canGoBack) router.history.back();
        else if (kept) void router.navigate({ to: "/teams/$team/heaps/$heap", params: kept });
      }}
      className="-ml-2 flex size-11 shrink-0 items-center justify-center rounded-lg text-ink-soft outline-none focus-visible:outline-2 focus-visible:outline-accent"
    >
      <ChevronLeft aria-hidden="true" className="size-6" />
    </button>
  );
}

/** The heap's context, after the heap name on the phone's top bar, on the heap's list (ux.md, Layout). */
function PhoneContextLink({ heapRef }: { heapRef: HeapRef | undefined }) {
  const onList = useMatch({ from: "/app/teams/$team/heaps/$heap", shouldThrow: false }) !== undefined;
  if (!onList || !heapRef) return null;
  return (
    <HeapContextLink
      heapRef={heapRef}
      className="flex size-11 shrink-0 items-center justify-center rounded-lg text-ink-soft outline-none focus-visible:outline-2 focus-visible:outline-accent"
    />
  );
}

/** Select, at the end of the phone's top bar, on a heap's list with no item open (ux.md, The list §19). */
function PhoneSelect({ heapRef }: { heapRef: HeapRef | undefined }) {
  const onList = useMatch({ from: "/app/teams/$team/heaps/$heap", shouldThrow: false }) !== undefined;
  const { item } = useParams({ strict: false });
  const { canSelect, selecting, enter } = useSelectMode(heapRef);
  if (!onList || item !== undefined || selecting || !canSelect) return null;
  return (
    <button
      type="button"
      onClick={enter}
      className="min-h-11 shrink-0 rounded-lg px-3 text-base font-medium text-accent-ink outline-none focus-visible:outline-2 focus-visible:outline-accent"
    >
      Select
    </button>
  );
}

/**
 * The phone's tabs (ux.md, Layout): Open, Waiting, Add in the middle under the thumb, Agents, and More for the rest,
 * Closed and Settings among it.
 */
function PhoneTabs({ me, heapRef }: { me: Me; heapRef: HeapRef }) {
  const links = useShellLinks(me, heapRef);
  const { item: itemKey } = useParams({ strict: false });
  const views = heapViews(heapRef, itemKey !== undefined);
  const tabs = useRef<HTMLElement>(null);
  usePhoneTabsHeight(tabs);
  const [adding, setAdding] = useState(false);
  // On the list, Add starts from its view; the heap's other pages have none.
  const view = useSearch({ from: "/app/teams/$team/heaps/$heap", shouldThrow: false });
  const { search } = useListSearch();
  // On All items there is no view to start from, but the item still opens over that page.
  const across = useAcrossHeaps();
  const onAll = across?.view === "open";
  // On the pages across heaps, Open and More's Closed and Activity are those pages.
  const all = across && acrossViews(across.team);
  const [more, setMore] = useState(false);
  // The heap's pages that only More leads to, so More shows as active on them.
  const onClosed = useMatch({ from: "/app/teams/$team/heaps/$heap/closed", shouldThrow: false }) !== undefined;
  const onActivity = useMatch({ from: "/app/teams/$team/heaps/$heap/activity", shouldThrow: false }) !== undefined;
  const onSettings = useMatch({ from: "/app/teams/$team/heaps/$heap/settings", shouldThrow: false }) !== undefined;
  const onData = useMatch({ from: "/app/teams/$team/data", shouldThrow: false }) !== undefined;
  const onMorePage =
    onClosed || onActivity || onSettings || onData || across?.view === "closed" || across?.view === "activity";

  return (
    <nav
      ref={tabs}
      aria-label="Heap views"
      className="fixed inset-x-0 bottom-0 z-10 grid grid-cols-5 items-end gap-1 border-t border-line bg-surface px-2 pt-1.5 pb-[max(env(safe-area-inset-bottom),0.375rem)] sm:hidden"
    >
      <NavLink {...(all?.open ?? views.open)} icon={List} label="Open" />
      <WaitingLink />
      <button
        type="button"
        aria-label="Add item"
        disabled={links.heap?.archived ?? false}
        onClick={() => setAdding(true)}
        className="-mt-6 size-14 justify-self-center rounded-[18px] bg-ink text-canvas shadow-lg outline-offset-2 focus-visible:outline-2 focus-visible:outline-accent disabled:opacity-50"
      >
        <Plus aria-hidden="true" className="mx-auto size-6" strokeWidth={2.25} />
      </button>
      <NavLink to="/agents" icon={Bot} label="Agents" />
      <button
        type="button"
        aria-expanded={more}
        {...(onMorePage && { "data-status": "active", "aria-current": "true" })}
        onClick={() => setMore(true)}
        className={`${navItemClass} outline-none focus-visible:outline-2 focus-visible:outline-accent aria-expanded:text-ink`}
      >
        <Ellipsis aria-hidden="true" className="size-5 shrink-0" />
        <span>More</span>
      </button>
      {adding && (
        <AddItemDialog
          heapRef={heapRef}
          view={view}
          search={search}
          acrossHeaps={onAll}
          onClose={() => setAdding(false)}
        />
      )}
      <MoreSheet me={me} heapRef={heapRef} all={all} isOpen={more} onClose={() => setMore(false)} />
    </nav>
  );
}

/**
 * More on a phone: the heap's closed items, settings and activity, and the team and account pages, as a card of 52 px rows above the tabs. It opens on
 * release, as a button does, so lifting the finger never picks a row.
 */
function MoreSheet({
  me,
  heapRef,
  all,
  isOpen,
  onClose,
}: {
  me: Me;
  heapRef: HeapRef;
  /** The views across heaps, on their pages: Closed and Activity are theirs, and the heap's Settings and Data stay out. */
  all: ReturnType<typeof acrossViews> | undefined;
  isOpen: boolean;
  onClose: () => void;
}) {
  const links = useShellLinks(me, heapRef);
  const views = heapViews(heapRef, false);
  const row = (label: string, note?: string) => (
    <>
      <span className="flex-1">{label}</span>
      {note && <span className="text-[13px] text-muted">{note}</span>}
    </>
  );

  return (
    <Sheet title="More" isOpen={isOpen} onClose={onClose} aboveTabs showTitle={false}>
      <nav aria-label="More" className="flex flex-col">
        <Link {...(all?.closed ?? views.closed)} onClick={onClose} className={sheetRowClass}>
          {row("Closed")}
        </Link>
        {!all && (
          <Link {...views.settings} onClick={onClose} className={sheetRowClass}>
            {row("Settings")}
          </Link>
        )}
        <Link {...(all?.activity ?? views.activity)} onClick={onClose} className={sheetRowClass}>
          {row("Activity")}
        </Link>
        {!all && (
          <Link {...views.data} onClick={onClose} className={sheetRowClass}>
            {row("Data")}
          </Link>
        )}
        {links.team && (
          <Link
            to="/teams/$team"
            params={{ team: links.team.slug }}
            // Not marked from the heap's own pages, which sit under the team's path.
            activeOptions={{ exact: true }}
            onClick={onClose}
            className={sheetRowClass}
          >
            {row(links.team.label, "Team")}
          </Link>
        )}
        {me.operator && (
          <Link to="/accounts" onClick={onClose} className={sheetRowClass}>
            {row("Accounts")}
          </Link>
        )}
        <Link {...links.teams} activeOptions={{ exact: true }} onClick={onClose} className={sheetRowClass}>
          {row(links.teams.label, links.teams.to === "/teams" ? String(me.teams.length) : undefined)}
        </Link>
        <Link to="/account" onClick={onClose} className={sheetRowClass}>
          {row("Account", `@${me.user.username}`)}
        </Link>
      </nav>
    </Sheet>
  );
}

/** Says when the heap is read-only, and lets admins unarchive it. */
function ArchivedNotice({ heapRef }: { heapRef: HeapRef }) {
  const { data: heap } = useHeap(heapRef);
  const { data: me } = useMe();
  const { unarchive, mutation: setArchived } = useArchiveHeap(heapRef.team);
  if (!heap || heap.archived_at === null) return null;
  const parentFirst = archivedParent(me, heapRef.team, heap);

  return (
    <div
      role="status"
      className="mt-4 flex flex-wrap items-center gap-2 rounded-lg border border-accent/40 bg-accent-soft px-3 py-2 text-sm text-accent-ink"
    >
      This heap is archived and read-only.
      {heap.allowed_actions.includes("unarchive") &&
        (parentFirst ? (
          <span>
            Unarchive{" "}
            <Link
              to="/teams/$team/heaps/$heap"
              params={{ team: heapRef.team, heap: parentFirst.slug }}
              className="font-medium underline"
            >
              {parentFirst.name}
            </Link>{" "}
            first.
          </span>
        ) : (
          <button
            type="button"
            disabled={setArchived.isPending}
            aria-busy={setArchived.isPending || undefined}
            onClick={() => unarchive(heap)}
            className="inline-flex items-center gap-2 font-medium underline disabled:not-aria-busy:opacity-50"
          >
            <Saving pending={setArchived.isPending} />
            Unarchive
          </button>
        ))}
      <ProblemText error={setArchived.error} />
    </div>
  );
}
