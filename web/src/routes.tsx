// The URL is the state: the heap and the page live in the route, so links and reloads work. Paths name teams, heaps
// and items by their handles (architecture.md, Handles), and `/h/…` short links expand to them.
import type { QueryClient } from "@tanstack/react-query";
import {
  type AnyRouteMatch,
  type AnyRouter,
  createRootRouteWithContext,
  createRoute,
  createRouter,
  Link,
  Outlet,
  redirect,
  useLocation,
  useParams,
  useSearch,
  useRouter,
} from "@tanstack/react-router";

import { isAccountNeeded, isNotFound, isUnauthenticated } from "./api/client";
import type { OAuthAuthorizationRequest } from "./api/schema";
import { useAuthorizationCheck, useSignOut } from "./api/queries/auth";
import { useHeap } from "./api/queries/heaps";
import { meQuery } from "./api/queries/me";
import { BASE } from "./basePath";
import { leaveAfterSignOut, takeKeptPage } from "./signOutRedirect";
import { parseAcrossSearch, parseListSearch, type ListSearch } from "./components/listView";
import { HeapNotFound, NotFound } from "./components/NotFound";
import { RequestId } from "./components/RequestId";
import { AllItemsPage } from "./pages/AllItemsPage";
import { AccountPage } from "./pages/AccountPage";
import { AccountsPage } from "./pages/AccountsPage";
import { AllActivityPage, HeapActivityPage, TeamActivityPage } from "./pages/ActivityPage";
import { AppLayout } from "./pages/AppLayout";
import { AuthorizePage } from "./pages/AuthorizePage";
import { AuthPage } from "./pages/AuthPage";
import { AgentsPage } from "./pages/AgentsPage";
import { AllClosedPage, ClosedPage } from "./pages/ClosedPage";
import { DocumentPage } from "./pages/DocumentPage";
import { HtmlBlockPage } from "./pages/HtmlBlockPage";
import { htmlBlockAddress } from "./components/HtmlFrame";
import { DataPage, type DataSearch } from "./pages/DataPage";
import { HeapPage } from "./pages/HeapPage";
import { HeapContextSettings, HeapGeneralSettings, HeapSettingsLayout } from "./pages/HeapSettingsPage";
import { InvitePage } from "./pages/InvitePage";
import { ParametersPage } from "./pages/ParametersPage";
import { ProviderStepPage } from "./pages/ProviderStepPage";
import { HeapRankingSettings } from "./pages/RankingPage";
import { ChangeEmailPage } from "./pages/ChangeEmailPage";
import { ConfirmPage } from "./pages/ConfirmPage";
import { ResetPage } from "./pages/ResetPage";
import { TagsPage } from "./pages/TagsPage";
import { TeamPage } from "./pages/TeamPage";
import { TeamsPage } from "./pages/TeamsPage";
import { WaitingPage } from "./pages/WaitingPage";

const linkClass = "text-sky-700 hover:underline dark:text-sky-400";

/** What route options need of the router, which they can't reach: the router's own matching of a path. */
type RouteMatcher = { matchRoutes: (pathname: string, search: object) => AnyRouteMatch[] };

const rootRoute = createRootRouteWithContext<{ queryClient: QueryClient; router: RouteMatcher }>()({
  component: Outlet,
});

/**
 * Sign-in's search for a user sent there from `href`, a path in the app with its search and hash, so signing in
 * returns there. Nothing for `/`, where signing in lands anyway.
 */
export function signInSearch(href: string): { redirect?: string } {
  return href === "/" ? {} : { redirect: href };
}

/**
 * `href`, the router's address of the page the browser shows, as the browser has it, when the browser does show
 * that page. The router reads each query value as JSON and writes it back, so `state=1e3` comes back as
 * `state=1000` and `state="abc"` as `state=abc`. An OAuth client's `state` has to come back exactly as it sent it.
 * While a navigation is pending, the browser still shows the page it's leaving, so `href` stays as it is.
 */
export function pageHref(href: string): string {
  const { pathname, search, hash } = window.location;
  const path = pathname.startsWith(BASE) ? pathname.slice(BASE.length) : pathname;
  const routerPath = href.split(/[?#]/)[0];
  return path === routerPath ? path + search + hash : href;
}

/** Whether `pathname` is sign-in's, by the router's matching, so `/LOGIN` counts too. */
export function isSignInPath(router: ReturnType<typeof useRouter>, pathname: string): boolean {
  return router.matchRoutes(pathname, {}).some((match) => match.routeId === loginRoute.id);
}

/** Whether `pathname` is the username step's, by the router's matching. */
export function isProviderStepPath(router: ReturnType<typeof useRouter>, pathname: string): boolean {
  return router.matchRoutes(pathname, {}).some((match) => match.routeId === providerStepRoute.id);
}

/**
 * Whether `pathname` is a page a link opens, an invite link's, a password reset link's or an email confirmation
 * link's, which handles its own sign-in: signed out is one of the invite page's states, and the reset and confirm
 * pages sign the visitor in as the link's user whoever they are, so a `401` there doesn't send the user to sign-in.
 */
export function handlesOwnSignIn(router: ReturnType<typeof useRouter>, pathname: string): boolean {
  return router
    .matchRoutes(pathname, {})
    .some(
      (match) =>
        match.routeId === inviteRoute.id || match.routeId === resetRoute.id || match.routeId === confirmRoute.id,
    );
}

/**
 * An item key as `domain::handle::ItemKey` makes them: five characters of lowercase Crockford base32, at least one a
 * digit. The notice names an item only when its segment has this shape, so a crafted link can't put its own words
 * there.
 */
const ITEM_KEY = /^(?=.*\d)[0-9a-hjkmnp-tv-z]{5}$/;

/**
 * `redirect` as a page of the app to return to after sign-in, with the router's matches for it and its query, or
 * nothing when it isn't one. A crafted link such as `?redirect=//evil.example` mustn't send a user who signs in to
 * another site, and sign-in itself, or any other path outside the signed-in app, isn't worth returning to; the one
 * page outside it that is, is connecting a client such as the CLI. A path inside it that no page answers, such as
 * `/teams/a/zzz`, still matches loosely and opens the app's not-found, which is harmless. An invite link's page is
 * one too: a sign-in that started on it comes back to it.
 */
function toAppPage(router: RouteMatcher, redirect: string | undefined) {
  if (!redirect?.startsWith("/") || redirect.startsWith("//") || redirect.startsWith("/\\")) return undefined;
  // The URL parser drops tabs and newlines and resolves dot segments, so `/\t/evil.example` is another origin and
  // `/.//evil.example` comes out as `//evil.example`. Check what it gives, not what came in.
  const url = new URL(redirect, window.location.origin);
  if (url.origin !== window.location.origin || url.pathname.startsWith("//")) return undefined;
  // Only the signed-in app, connecting a client and an invite link send users here; sign-in is outside all of them,
  // whatever the case of `/LOGIN`.
  const matches = router.matchRoutes(url.pathname, {});
  const known = matches.some(
    (match) => match.routeId === appRoute.id || match.routeId === authorizeRoute.id || match.routeId === inviteRoute.id,
  );
  if (!known) return undefined;
  return { href: url.pathname + url.search + url.hash, matches, search: url.searchParams };
}

/**
 * Leaves sign-in for `page`, as `toAppPage` read it from the `redirect` the sign-in started with, or for `/`: the
 * login page's and the username step's way on once signed in.
 */
function goAfterSignIn(router: ReturnType<typeof useRouter>, page: ReturnType<typeof toAppPage>) {
  // The consent page is loaded afresh, so its query arrives exactly as the client wrote it (see `pageHref`).
  if (page?.matches.some((match) => match.routeId === authorizeRoute.id)) window.location.replace(BASE + page.href);
  // With `href`, the router takes the whole location from it; without, it goes to `to`.
  else void router.navigate({ to: "/", href: page?.href, replace: true });
}

/** The OAuth authorization request in a query, its values as they came. The server checks every one. */
function toAuthorizationRequest(search: Record<string, unknown>): OAuthAuthorizationRequest {
  const keys = [
    "response_type",
    "client_id",
    "redirect_uri",
    "code_challenge",
    "code_challenge_method",
    "state",
  ] as const;
  const request: OAuthAuthorizationRequest = {};
  for (const key of keys) {
    const value = search[key];
    if (typeof value === "string") request[key] = value;
  }
  return request;
}

const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/login",
  // `sign_in_error` and `login` come from the server's callback after a refused sign-in through the provider.
  validateSearch: (search: Record<string, unknown>): { redirect?: string; sign_in_error?: string; login?: string } => ({
    ...(typeof search.redirect === "string" && { redirect: search.redirect }),
    ...(typeof search.sign_in_error === "string" && { sign_in_error: search.sign_in_error }),
    ...(typeof search.login === "string" && { login: search.login }),
  }),
  // Back from the provider's sign-out, which names no page: the one the person signed out on, if one was kept.
  beforeLoad: ({ search, context }) => {
    if (search.redirect !== undefined) return;
    const kept = takeKeptPage();
    // The page itself, as the plain sign-out reloads it: it shows signed out, or sends the person back here with
    // its own `redirect`.
    const page = toAppPage(context.router, kept);
    if (page) window.location.replace(BASE + page.href);
  },
  component: function LoginRoute() {
    const router = useRouter();
    const { redirect, sign_in_error: refusal, login } = loginRoute.useSearch();
    const page = toAppPage(router, redirect);
    // The router's own matching says whether the link is to an item, and which.
    const item = page?.matches.find((match) => match.routeId === itemRoute.id);
    const segment = item && "item" in item.params ? String(item.params.item) : undefined;
    const itemKey = segment && ITEM_KEY.test(segment) ? segment : undefined;
    // Connecting a client names it as the server does, once the server has checked the request.
    const connecting = page?.matches.some((match) => match.routeId === authorizeRoute.id) ?? false;
    const client = useAuthorizationCheck(toAuthorizationRequest(Object.fromEntries(page?.search ?? [])), {
      enabled: connecting,
    }).data;
    let notice: string | undefined;
    if (connecting) notice = `Sign in to connect ${client?.display_name ?? "the app"}.`;
    else if (page) notice = itemKey ? `Sign in to open the link to ${itemKey}.` : "Sign in to open that page.";
    return (
      <AuthPage
        notice={notice}
        providerRedirect={page?.href}
        refusal={refusal}
        initialLogin={login}
        onSignedIn={() => goAfterSignIn(router, page)}
      />
    );
  },
});

/**
 * The username step of a first sign-in through the provider, or behind a sign-on proxy of a first visit, outside the
 * app's shell like sign-in. It has no guard: the browser holds no session yet, and the page makes no request that a
 * `401` could answer. Behind the proxy the response names no page, so the `redirect` search says where the person
 * was going.
 */
const providerStepRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/login/provider",
  validateSearch: (search: Record<string, unknown>): { redirect?: string } => ({
    ...(typeof search.redirect === "string" && { redirect: search.redirect }),
  }),
  component: function ProviderStepRoute() {
    const router = useRouter();
    const { redirect } = providerStepRoute.useSearch();
    return (
      <ProviderStepPage redirect={redirect} onSignedIn={(page) => goAfterSignIn(router, toAppPage(router, page))} />
    );
  },
});

/**
 * The page an invite link opens (ux.md, Invite page), outside the app's shell like sign-in. It has no guard: signed
 * out is a normal state of it, and the page decides what to show.
 */
const inviteRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/invite/$token",
  component: function InviteRoute() {
    return <InvitePage token={inviteRoute.useParams().token} />;
  },
});

/**
 * The page a password reset link opens (ux.md, Reset page), outside the app's shell like sign-in. It has no guard:
 * holding the link is the permission, whether signed in or not.
 */
const resetRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/reset/$token",
  component: function ResetRoute() {
    return <ResetPage token={resetRoute.useParams().token} />;
  },
});

/**
 * The page an email change link opens (ux.md, Change-email page), outside the app's shell like sign-in. It has no
 * guard: holding the link is the permission, whether signed in or not.
 */
const changeEmailRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/change-email/$token",
  component: function ChangeEmailRoute() {
    return <ChangeEmailPage token={changeEmailRoute.useParams().token} />;
  },
});

/**
 * The page an email confirmation link opens (ux.md, Confirm page), outside the app's shell like sign-in. It has no
 * guard: holding the link is the permission, whether signed in or not, and it signs the visitor in as the link's user.
 */
const confirmRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/confirm/$token",
  component: function ConfirmRoute() {
    return <ConfirmPage token={confirmRoute.useParams().token} />;
  },
});

/**
 * Connecting a client such as the CLI to the user's account (OAuth's consent page), outside the app's shell like
 * sign-in. A signed-out visit signs in first and comes back.
 */
const authorizeRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/oauth/authorize",
  beforeLoad: async ({ context, location }) => {
    try {
      await context.queryClient.ensureQueryData(meQuery);
    } catch (error) {
      if (isUnauthenticated(error)) throw redirect({ to: "/login", search: signInSearch(pageHref(location.href)) });
      if (isAccountNeeded(error)) {
        throw redirect({ to: "/login/provider", search: signInSearch(pageHref(location.href)) });
      }
      throw error;
    }
  },
  component: function AuthorizeRoute() {
    const router = useRouter();
    const signOut = useSignOut();
    // Re-rendered on every change of the address, but read from the browser's, as the router's isn't exact.
    useLocation();
    const request = toAuthorizationRequest(Object.fromEntries(new URLSearchParams(window.location.search)));
    // Signing out drops the whole cache while this page's queries still watch it, so sign-in is loaded afresh
    // rather than reached in place, as the way back here is.
    const href = pageHref(router.state.location.href);
    const toSignIn = `${BASE}/login?${new URLSearchParams(signInSearch(href)).toString()}`;
    return (
      <AuthorizePage
        request={request}
        onUseAnotherAccount={() =>
          signOut.mutate(undefined, {
            onSuccess: (signedOut) => {
              leaveAfterSignOut(signedOut, href, () => window.location.replace(toSignIn));
            },
          })
        }
      />
    );
  },
});

/** Sends someone who isn't signed in to sign-in, and back to `location` after. */
async function requireSignIn({
  context,
  location,
}: {
  context: { queryClient: QueryClient };
  location: { href: string };
}): Promise<void> {
  try {
    await context.queryClient.ensureQueryData(meQuery);
  } catch (error) {
    if (isUnauthenticated(error)) {
      // `href` is the router's, without the base path, as `redirect` wants it.
      throw redirect({ to: "/login", search: signInSearch(location.href) });
    }
    if (isAccountNeeded(error)) {
      throw redirect({ to: "/login/provider", search: signInSearch(location.href) });
    }
    throw error;
  }
}

const appRoute = createRoute({
  getParentRoute: () => rootRoute,
  id: "app",
  beforeLoad: requireSignIn,
  component: AppLayout,
});

/**
 * An HTML block of a version of a document, alone and full width, in a page of its own (ux.md, Documents). Outside the
 * app's shell, with a bar of its own above the frame, so the frame takes the window's full width. The block is always
 * in a frame: its own address is served to frames only, and the frame can't navigate this tab.
 */
const htmlBlockRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/teams/$team/heaps/$heap/items/$item/$document/versions/$version/blocks/$key",
  beforeLoad: requireSignIn,
  component: function HtmlBlockRoute() {
    const { team, heap, item, document, version, key } = htmlBlockRoute.useParams();
    const number = documentNumber(document);
    const versionNumber = /^[1-9]\d*$/.test(version) ? Number(version) : undefined;
    if (number === undefined || versionNumber === undefined) {
      return <NotFound heading="Page not found" line="There's nothing at this address." />;
    }
    return (
      <HtmlBlockPage
        heap={{ team, heap }}
        item={item}
        number={number}
        version={versionNumber}
        address={htmlBlockAddress({ team, heap }, item, number, versionNumber, key)}
      />
    );
  },
});

const indexRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/",
  beforeLoad: async ({ context, location }) => {
    const me = await context.queryClient.ensureQueryData(meQuery);
    // The person's default heap, while it is active and still one of theirs; otherwise the first active heap of the
    // first team that has one. The state goes along, so the line the reset page lands with (`notice`) reaches the heap.
    const heaps = me.teams.flatMap((team) => team.heaps.map((heap) => ({ team, heap })));
    const start =
      heaps.find(({ heap }) => heap.id === me.default_heap && !heap.archived) ??
      heaps.find(({ heap }) => !heap.archived);
    if (start) {
      throw redirect({
        to: "/teams/$team/heaps/$heap",
        params: { team: start.team.slug, heap: start.heap.slug },
        state: location.state,
      });
    }
  },
  component: function NoHeaps() {
    return (
      <p className="py-16 text-center text-stone-500">
        You don't have any heaps yet.{" "}
        <Link to="/teams" className={linkClass}>
          Create a team
        </Link>{" "}
        to start one.
      </p>
    );
  },
});

const heapRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/heaps/$heap",
  validateSearch: parseListSearch,
  component: function HeapRoute() {
    const { team, heap } = heapRoute.useParams();
    // The item route is a child, so the list stays mounted, and keeps its place, while an item opens over it.
    const { item } = useParams({ strict: false });
    // The heap under this one that the open item is in, set by the item route.
    const { in: itemHeap } = useSearch({ strict: false });
    const view = heapRoute.useSearch();
    const navigate = heapRoute.useNavigate();
    // A new key per heap resets the session-stable ranking time. View changes replace the history entry, so Back
    // leaves the list instead of stepping through filter clicks.
    return (
      <HeapPage
        key={`${team}/${heap}`}
        heap={{ team, heap }}
        itemKey={item}
        itemHeap={itemHeap}
        view={view}
        // Select mode stays, so changing the view doesn't leave it; the rest of the history state goes, as before.
        onViewChange={(next) =>
          void navigate({
            // The open item stays: `in` is not a view setting, but without it the item would be another one.
            // (The route's own search type doesn't list the item route's `in`.)
            search: { ...parseListSearch(next), in: itemHeap } as ListSearch,
            replace: true,
            state: (prev) => (prev.selecting ? { selecting: true } : {}),
          })
        }
      />
    );
  },
});

/** An item, by its key, open over its heap's list (ux.md, The item). `HeapPage` shows it. */
const itemRoute = createRoute({
  getParentRoute: () => heapRoute,
  path: "items/$item",
  // `full=1` shows the item full screen (ux.md, The item); any other value means nothing.
  // `in` is the slug of the heap under this one that the item is in, when the list shows its items too (ux.md, The list).
  validateSearch: (search: Record<string, unknown>): { full?: 1; in?: string } => ({
    ...(search.full === 1 || search.full === "1" ? { full: 1 as const } : {}),
    ...(typeof search.in === "string" && search.in !== "" ? { in: search.in } : {}),
  }),
});

function isPositiveInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value > 0;
}

/** `d3` as a document's number, 3; anything else isn't a document. */
function documentNumber(segment: string): number | undefined {
  const match = /^d([1-9]\d*)$/.exec(segment);
  return match ? Number(match[1]) : undefined;
}

/**
 * A document of an item, by its number as `d1`, on a page of its own (ux.md, Documents). `v` is the version to read, a
 * positive integer; without it, the latest. `from`, also a positive integer, turns on the Show changes view: the
 * version compared with version `from`.
 */
const documentRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/heaps/$heap/items/$item/$document",
  validateSearch: (search: Record<string, unknown>): { v?: number; from?: number } => ({
    ...(isPositiveInteger(search.v) ? { v: search.v } : {}),
    ...(isPositiveInteger(search.from) ? { from: search.from } : {}),
  }),
  component: function DocumentRoute() {
    const { team, heap, item, document } = documentRoute.useParams();
    const { v, from } = documentRoute.useSearch();
    const navigate = documentRoute.useNavigate();
    const number = documentNumber(document);
    if (number === undefined) {
      return <NotFound heading="Page not found" line="There's nothing at this address." />;
    }
    // Each pick is a step of the history, so Back returns to the version or view before.
    return (
      <DocumentPage
        key={`${team}/${heap}/${item}/${number}`}
        heap={{ team, heap }}
        item={item}
        number={number}
        version={v}
        from={from}
        onSearch={(next) => void navigate({ search: next })}
      />
    );
  },
});

const closedRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/heaps/$heap/closed",
  component: function ClosedRoute() {
    const { team, heap } = closedRoute.useParams();
    return <ClosedPage heap={{ team, heap }} />;
  },
});

/** The heap's settings, a tab per child route (ux.md, Heap settings). */
const heapSettingsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/heaps/$heap/settings",
  component: function HeapSettingsRoute() {
    const { team, heap } = heapSettingsRoute.useParams();
    const record = useHeap({ team, heap });
    // Another heap starts afresh, but a new link name for this one keeps the page as it is, with focus where it was.
    // So it's keyed by the heap's ID, and waits for it rather than rendering once under another key. A new link
    // name's heap is already cached under it, so it doesn't load again.
    // A failed refetch keeps the heap it had, so the page stays; the error shows only when there's no heap to show.
    if (record.data) return <HeapSettingsLayout key={record.data.id} heap={{ team, heap }} />;
    if (record.isError) {
      if (isNotFound(record.error)) return <HeapNotFound />;
      return (
        <>
          <p role="alert" className="py-16 text-center text-overdue-ink">
            {record.error.message}
          </p>
          <RequestId error={record.error} className="justify-center" />
        </>
      );
    }
    return <p className="py-16 text-center text-muted">Loading…</p>;
  },
});

const heapGeneralSettingsRoute = createRoute({
  getParentRoute: () => heapSettingsRoute,
  path: "/",
  component: function HeapGeneralSettingsRoute() {
    const { team, heap } = heapGeneralSettingsRoute.useParams();
    return <HeapGeneralSettings heap={{ team, heap }} />;
  },
});

const heapContextSettingsRoute = createRoute({
  getParentRoute: () => heapSettingsRoute,
  path: "context",
  component: function HeapContextSettingsRoute() {
    const { team, heap } = heapContextSettingsRoute.useParams();
    return <HeapContextSettings heap={{ team, heap }} />;
  },
});

const tagsRoute = createRoute({
  getParentRoute: () => heapSettingsRoute,
  path: "tags",
  component: function TagsRoute() {
    const { team, heap } = tagsRoute.useParams();
    return <TagsPage heap={{ team, heap }} />;
  },
});

const parametersRoute = createRoute({
  getParentRoute: () => heapSettingsRoute,
  path: "parameters",
  component: function ParametersRoute() {
    const { team, heap } = parametersRoute.useParams();
    return <ParametersPage heap={{ team, heap }} />;
  },
});

const rankingRoute = createRoute({
  getParentRoute: () => heapSettingsRoute,
  path: "ranking",
  component: function RankingRoute() {
    const { team, heap } = rankingRoute.useParams();
    return <HeapRankingSettings heap={{ team, heap }} />;
  },
});

// Tags and Parameters were the heap's own pages before they became tabs of its settings; links to them still work.
const oldTagsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/heaps/$heap/tags",
  beforeLoad: ({ params }) => {
    throw redirect({ to: "/teams/$team/heaps/$heap/settings/tags", params, replace: true });
  },
});

const oldParametersRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/heaps/$heap/parameters",
  beforeLoad: ({ params }) => {
    throw redirect({ to: "/teams/$team/heaps/$heap/settings/parameters", params, replace: true });
  },
});

const heapActivityRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/heaps/$heap/activity",
  component: function HeapActivityRoute() {
    const { team, heap } = heapActivityRoute.useParams();
    return <HeapActivityPage key={`${team}/${heap}`} heap={{ team, heap }} />;
  },
});

const teamsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams",
  component: TeamsPage,
});

const teamRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team",
  // `leave=1` opens the Leave team confirm, which a notification links to (ux.md, Notifications); any other value means nothing.
  validateSearch: (search: Record<string, unknown>): { leave?: 1 } => ({
    ...(search.leave === 1 || search.leave === "1" ? { leave: 1 as const } : {}),
  }),
  component: function TeamRoute() {
    const { team } = teamRoute.useParams();
    const { leave } = teamRoute.useSearch();
    return <TeamPage key={team} team={team} leaveOpen={leave === 1} />;
  },
});

const teamActivityRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/activity",
  component: function TeamActivityRoute() {
    const { team } = teamActivityRoute.useParams();
    return <TeamActivityPage key={team} team={team} />;
  },
});

/** What happened in a team's heaps, or one of them, over 7, 30 or 90 days (ux.md, Data). */
const dataRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/teams/$team/data",
  // Anything else is dropped, which reads as the default: all heaps, 30 days.
  validateSearch: (search: Record<string, unknown>): DataSearch => ({
    ...(typeof search.heap === "string" && search.heap !== "" && { heap: search.heap }),
    ...((search.days === 7 || search.days === 30 || search.days === 90) && { days: search.days }),
  }),
  component: function DataRoute() {
    const { team } = dataRoute.useParams();
    const search = dataRoute.useSearch();
    const navigate = dataRoute.useNavigate();
    // Each choice is a step of the history, so Back goes through them.
    return <DataPage key={team} team={team} search={search} onChange={(next) => void navigate({ search: next })} />;
  },
});

// Short links (architecture.md, Handles): the handles alone, in fixed positions, swapped for the full path as they open.
// The router does it, so the server needs no route for them.
const shortTeamRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/h/$team",
  beforeLoad: ({ params }) => {
    throw redirect({ to: "/teams/$team", params, replace: true });
  },
});

const shortHeapRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/h/$team/$heap",
  beforeLoad: ({ params }) => {
    throw redirect({ to: "/teams/$team/heaps/$heap", params, replace: true });
  },
});

const shortItemRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/h/$team/$heap/$item",
  beforeLoad: ({ params }) => {
    throw redirect({ to: "/teams/$team/heaps/$heap/items/$item", params, replace: true });
  },
});

const shortDocumentRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/h/$team/$heap/$item/$document",
  validateSearch: documentRoute.options.validateSearch,
  beforeLoad: ({ params, search }) => {
    throw redirect({
      to: "/teams/$team/heaps/$heap/items/$item/$document",
      params,
      search,
      replace: true,
    });
  },
});

/** What agents finished, across the heaps (ux.md, Agents). */
const agentsRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/agents",
  component: AgentsPage,
});

/** Every open question across the heaps (ux.md, Waiting for me). */
const waitingRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/waiting",
  component: WaitingPage,
});

/**
 * Every open item across the heaps in one list (ux.md, All items). The item open over it is in the search, as
 * `team/heap/key`, because a key is only unique within its heap.
 */
const allRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/all",
  validateSearch: parseAcrossSearch,
  component: function AllRoute() {
    const view = allRoute.useSearch();
    const navigate = allRoute.useNavigate();
    // View changes replace the history entry, as the heap list's do, and the open item stays open. Choosing another
    // team is a step of its own, so Back returns to the list as it was.
    return (
      <AllItemsPage
        view={view}
        onViewChange={(next) =>
          void navigate({
            search: parseAcrossSearch({ ...next, item: view.item }),
            replace: next.team === view.team,
          })
        }
      />
    );
  },
});

/** The team a page across heaps is limited to: `?team=<slug>`, and nothing else. */
const parseAcrossTeam = (search: Record<string, unknown>): { team?: string } =>
  typeof search.team === "string" && search.team !== "" ? { team: search.team } : {};

/** The closed items of every heap, or of one team's (ux.md, All items). */
const allClosedRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/all/closed",
  validateSearch: parseAcrossTeam,
  component: function AllClosedRoute() {
    return <AllClosedPage team={allClosedRoute.useSearch().team} />;
  },
});

/** What happened in every heap, or in one team's (ux.md, All items). */
const allActivityRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "/all/activity",
  validateSearch: parseAcrossTeam,
  component: function AllActivityRoute() {
    return <AllActivityPage team={allActivityRoute.useSearch().team} />;
  },
});

const accountRoute = createRoute({ getParentRoute: () => appRoute, path: "/account", component: AccountPage });

/** Every account on the server, for operators (ux.md, Accounts). Anyone else sees the not-found page. */
const accountsRoute = createRoute({ getParentRoute: () => appRoute, path: "/accounts", component: AccountsPage });

/** Any address nothing else answers. Under the app, so it signs in first and shows inside the shell. */
const notFoundRoute = createRoute({
  getParentRoute: () => appRoute,
  path: "$",
  component: () => (
    <NotFound
      heading="Page not found"
      line="There's nothing at this address. Check the link, or start again from Waiting for me."
    />
  ),
});

const routeTree = rootRoute.addChildren([
  loginRoute,
  providerStepRoute,
  inviteRoute,
  resetRoute,
  changeEmailRoute,
  confirmRoute,
  authorizeRoute,
  shortTeamRoute,
  shortHeapRoute,
  shortItemRoute,
  shortDocumentRoute,
  htmlBlockRoute,
  appRoute.addChildren([
    indexRoute,
    heapRoute.addChildren([itemRoute]),
    documentRoute,
    closedRoute,
    heapSettingsRoute.addChildren([
      heapGeneralSettingsRoute,
      heapContextSettingsRoute,
      tagsRoute,
      parametersRoute,
      rankingRoute,
    ]),
    oldTagsRoute,
    oldParametersRoute,
    heapActivityRoute,
    teamsRoute,
    teamRoute,
    teamActivityRoute,
    dataRoute,
    waitingRoute,
    agentsRoute,
    allRoute,
    allClosedRoute,
    allActivityRoute,
    accountRoute,
    accountsRoute,
    notFoundRoute,
  ]),
]);

export function createAppRouter(queryClient: QueryClient) {
  // Route options see the router's context but not the router, so it carries the one thing they need of it.
  const created: { router?: AnyRouter } = {};
  const matcher: RouteMatcher = {
    matchRoutes: (pathname, search) => created.router?.matchRoutes(pathname, search) ?? [],
  };
  const router = createRouter({
    routeTree,
    context: { queryClient, router: matcher },
    defaultPreload: "intent",
    // Vite's base, which is the root unless the app is built for another.
    basepath: import.meta.env.BASE_URL,
  });
  created.router = router;
  return router;
}

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof createAppRouter>;
  }
}

declare module "@tanstack/history" {
  interface HistoryState {
    /** Set on the way into an item from a page of the app, so closing the item goes back there. */
    closesBack?: boolean;
    /** Set on the way from an item's pane to its full screen, so leaving full screen goes back to the pane. */
    fullBack?: boolean;
    /** Set on the entry of a heap's list in select mode, so Back leaves select mode. */
    selecting?: boolean;
    /** Set on the entry the Find palette opens, so Back closes it. */
    finding?: boolean;
    /** Set on each click of an agent's mark in a history, so a second click on the same run is a new location. */
    runLinkedAt?: number;
    /**
     * Set on the way to where the user lands after the invite or reset page, holding the line the shell shows once:
     * "You joined Acme." or "Password changed. You're signed in."
     */
    notice?: string;
  }
}
