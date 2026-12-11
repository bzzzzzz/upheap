# Decisions

The few choices that are costly to reverse, with the reasons, so they aren't reopened by accident or without the
context. [architecture.md](architecture.md) describes the mechanisms these choices led to.

A choice gets an entry when it had a real alternative someone would propose again, it shapes stored data, a public
interface or several components, and its reason can't be read from the code. Any other choice gets a "because"
where architecture.md or ux.md describes the mechanism, a code comment, or a line in its pull request.

One entry per decision, appended at the end, each with the **context**, the **decision**, what it was chosen
**instead of**, and the **consequences**. An entry isn't rewritten once made; when a later decision replaces it,
both say so. The numbers have gaps: an entry that no longer passes the bar is removed, and its number isn't reused.

## 1. A stable order comes from a frozen `as_of`, not from server state

**Context.** The list must not reorder on its own during a session (product.md, Priority §5), while an edited item
should move at once and teammates' edits should still show up.

**Decision.** The score is a deterministic function of item data and time, so the server returns an `as_of` with
the first list and the client echoes it on later requests. Edits move because their data changed, not because
time did; teammates' edits arrive on the next refetch, animated, like one's own.

**Instead of.** A server-side snapshot per session, or a list frozen until the user refreshes.

**Consequences.** No server state and nothing to expire; reloading drops `as_of` and re-ranks; the server
ignores an `as_of` more than about a day old; a single item's labels, computed at the current time, can read a day
ahead of the list's.

## 2. The timezone comes from the client on every request

**Context.** Due labels, "overdue", the closed list's groups and the time labels in histories depend on the
reader's timezone, and nothing is stored with one.

**Decision.** Every instant is stored and sent as UTC. Clients send the device's IANA timezone in a `Time-Zone`
header, and dates without a time are stored as the end of that day in the request's timezone.

**Instead of.** A timezone saved per user on the server.

**Consequences.** Every client, the CLI and the local build included, sends the header. The local build ships the
time zone database in its wasm. The reopen window is measured in hours from `closed_at`, so it's timezone-free.

## 3. The whole heap in one response, and text search on the client

**Context.** A heap is expected to hold at most a few thousand open items.

**Decision.** The ranked list endpoint returns every open item at once, and the client searches titles and
descriptions over what it holds. Filters and sorts stay on the server, because they decide what's pinned and
grouped, and ranking runs over every non-closed item so blockers inherit from hidden items too.

**Instead of.** Pagination and a server search endpoint from the start.

**Consequences.** No request per keystroke, and stable positions are trivial. If heaps outgrow the assumption,
the list's own search moves to the server behind a `q=` parameter with per-database full-text indexes. Finding an
item in any heap, closed ones included, is a separate search on the server, as portable `LIKE`
([architecture.md](architecture.md#search)). The size assumption is written down in
[architecture.md](architecture.md#computation).

## 4. The ranking formula is a version in code, not a setting per heap

**Context.** The formula was expected to change as the product found its shape, and the requirements left it open.

**Decision.** `rank` takes a `FormulaVersion`; the server uses one version, set in code. Tests pin orderings per
version. `V2` replaced `V1` by adding need, both as a factor and as the rate items age at; items from before
count as expected, the step that leaves their age as it was.

**Instead of.** Storing a formula version per heap, or exposing the formula's shape to clients.

**Consequences.** A formula change is an explicit test update and needs no migration, because scores are never
stored. Switching from `V1` to `V2` kept most relative orders; blockers were the exception, since a blocker takes
on a boosted copy of a higher base score and can move above an item it was just below.

## 6. Effort, impact and need are item columns, not custom parameters

**Context.** Custom parameters already model "an option from an ordered list, with a weight per heap".

**Decision.** Effort, impact and need are fixed columns on `items`, with their weights on `heaps` beside the
parameter weights. Effort and impact share one weight: they count together as value per effort.

**Instead of.** Three built-in parameters.

**Consequences.** They exist in every heap, can't be archived or renamed, and the ranking can combine effort and
impact in one factor. The heap row plus the parameter weights make up the whole ranking policy.

## 7. Usernames are the slugs of personal teams

**Context.** Usernames and team slugs both appear right after `/teams/` in URLs, so they must never collide.

**Decision.** Every user has a personal team whose slug is their username, linked by `teams.personal_user_id`.
One unique index on `teams.slug` covers both. The personal team takes no members, and its slug never changes.

**Instead of.** A separate `users.username` column with a cross-table uniqueness check.

**Consequences.** `/teams/eugene` is always Eugene's personal team. A personal team can't be shared, so anything
shared lives in another team. Handles in general sit beside the UUIDs rather than replacing them, so a slug can
change without touching foreign keys ([architecture.md](architecture.md#handles)).

## 8. Cross-site request forgery is blocked by a custom header, not per-session tokens

**Context.** The web app signs in with a cookie, so state-changing requests need protection against cross-site
forgery.

**Decision.** Every state-changing request carries an `X-CSRF-Protection` header, and the session cookie is
`SameSite=Lax`.

**Instead of.** A per-session CSRF token embedded in pages or responses.

**Consequences.** Browsers only let same-origin scripts set custom headers (cross-origin ones need a CORS
preflight the server never approves), so the header alone proves the request came from the app. There is nothing
to issue, store or rotate. Requests authenticated by a bearer token don't need the header, since CSRF is a cookie
problem.

## 9. The OAuth client registry is a constant, and redirect URIs are loopback only

**Context.** The CLI signs in through the browser with the authorization code flow and PKCE.

**Decision.** Only registered first-party public clients are allowed; the registry is a constant in `domain::oauth`
with one client, `upheap-cli`. Redirect URIs must be `http://127.0.0.1` or `http://[::1]` on any port (RFC 8252).
A request that's wrong in some other way than its client or redirect URI is shown as an error in the browser
rather than redirected back to the client.

**Instead of.** Client registration in the database, `localhost` and custom-scheme redirects, and RFC 6749's
`redirect_uri?error=invalid_request` for malformed requests.

**Consequences.** No client management UI or table. A second client is a code change. The only client is
first-party, so a malformed request is a bug the person at the browser should see; the CLI gives up waiting after
a few minutes.

## 10. Refresh tokens rotate in families, and reuse revokes the family

**Context.** CLI access tokens should be short-lived, and a stolen refresh token must not grant access for long.

**Decision.** Each sign-in by a client is a family. Every refresh uses the token up and issues a new pair in the
family; a refresh token or code presented a second time revokes the whole family, the legitimate client included.
Access tokens last 15 minutes, refresh tokens 30 days from their issue.

**Instead of.** Long-lived access tokens, or refresh tokens that stay valid after use.

**Consequences.** A client in use stays signed in indefinitely, except a provider account's, which ends 90 days after
the last provider sign-in in the browser and goes back to the browser; a copied token ends the sign-in for everyone,
which the real user notices and repairs by signing in again. Revocation and refresh serialise on the family row.
Tokens carry the user's full permissions; scopes can be added later since they would only narrow a role.

## 11. Sign-in attempts are limited per address, not per IP

**Context.** Password guessing must be slowed, and the server sits behind a proxy, so it doesn't know client
addresses.

**Decision.** Five attempts per address per 15-minute window, counted in the database so the limit holds across
instances, with unknown addresses counted the same way so a refusal reveals nothing.

**Instead of.** A per-IP limit in the server, or a limit only in the proxy.

**Consequences.** Someone who knows an address can keep its owner out by using up its attempts each window; that
is the price of a limit per address. Spraying one password across many accounts is left to the reverse proxy.
Attempts are refused before any password is hashed, so a flood costs no argon2 work.

## 12. Portable SQL over per-database features

**Context.** The product runs on SQLite, MySQL and Postgres, and the local build runs SQLite in the browser.

**Decision.** No JSON column types, database-specific full-text search, triggers or stored procedures. IDs are
`CHAR(36)`, timestamps `BIGINT` milliseconds, structured data JSON in `TEXT` that is never queried, and
case-insensitive uniqueness a lowercased key column, not a collation.

**Instead of.** Native UUID, timestamp and JSON types, and each database's own search.

**Consequences.** Every query works everywhere, and CI runs the suites on all three: on every push to main, which
Deploy waits for, and on a pull request that changes `crates/store` or `crates/api`. Other pull requests run them on
SQLite only, because the MySQL and Postgres runs took most of CI's time and SQL lives in those two crates; a
portability bug from elsewhere, such as SQL built in another crate, is caught on main before it deploys. A pull
request that changes the root `Cargo.toml` or `Cargo.lock` runs them too, since pull requests merge without review
(decision 60). The Postgres port needed only small fixes, listed under "Portable SQL in practice" in
[architecture.md](architecture.md#data-model). Full-text search, if ever needed, is the one place a per-database path
is planned.

## 13. Migrations run at startup, with a lock on Postgres and MySQL

**Context.** The server is one binary, and on Cloud Run several instances may start at once.

**Decision.** The server runs pending migrations before it listens, and `/readyz` answers only after they finish.
On Postgres the run holds a transaction-scoped advisory lock, and on MySQL a named lock, so instances starting
together apply each migration once.

**Instead of.** A separate migrate step in the deploy, or an init container.

**Consequences.** Deploying is one image and one command. The lock is transaction-scoped because Neon's pooler
runs in transaction mode, where a session lock could be taken and released on different connections. SQLite has no
lock and isn't run with several instances.

## 15. Every handle follows a fixed word in the URL, and short links are expanded by the client

**Context.** Handles replaced UUIDs in URLs and API paths. A readable URL invites root-level names (`/eugene`),
which would collide with the app's own pages and the server's paths.

**Decision.** Every handle sits after a word saying what it is (`/teams/{team}/heaps/{heap}/items/{item}`), and
API paths have the same shape under `/api/v1`. Short links (`/h/team/heap/key`) carry handles alone, one per
position, and the web app's router expands them as they open.

**Instead of.** Root-level usernames and reserved-name lists, or a server redirect for short links.

**Consequences.** No name is reserved and new pages can be added anywhere. A web URL becomes its API call by adding
the prefix. Short links work in the local build, which has no server to redirect. The API has no short form.

## 16. Item keys are five random base32 characters

**Context.** Items need a handle people can read aloud, type into a terminal and paste into chat.

**Decision.** Five lowercase characters from Crockford's base32 alphabet (no `i`, `l`, `o`, `u`) with at least one
digit, drawn at random inside the insert transaction and retried on a clash with the heap's unique index.

**Instead of.** Sequential numbers per heap, as issue trackers use, or UUIDs in URLs.

**Consequences.** A key says nothing about an item's age or the heap's size. About 30 million keys per heap; a
clash is rare and a retry settles it. Keys are never reused, since items are never deleted. An item keeps its
key when it moves to another heap of its team unless the target heap has it, and then it gets a new one
([architecture.md](architecture.md), Handles). The service draws the random bytes from an injected
`RandomSource`, so tests can script keys.

## 20. Production runs on Cloud Run with Neon Postgres

**Context.** A small deployment should cost close to nothing when idle. Cloud Run has no persistent disk, so SQLite
can't hold production data there, and most serverless databases that scale to zero speak Postgres.

**Decision.** Cloud Run for the app and Neon Postgres, through its pooled endpoint, for the database. Postgres
joined the supported databases and the CI matrix.

**Instead of.** A machine with SQLite or MySQL on a disk, or a serverless MySQL such as TiDB or Aiven.

**Consequences.** An external database and a small pool per instance; TLS at Cloud Run with no reverse proxy; no
background work between requests, so any timer would have to be Cloud Scheduler calling an endpoint; cold starts of
about a second. Neon's pooler runs in transaction mode, which is why the migration lock is transaction-scoped
(decision 13). Running the suites on Postgres found four portability fixes, listed in
[architecture.md](architecture.md#data-model). The setup is in [operations.md](../operator/operations.md).

## 22. One React app for every width

**Context.** The web app has to work on phones as well as laptops, in both the server and the local build.

**Decision.** One React app whose layout changes with the width: bottom tabs and sheets on a phone, a rail and a
panel on a tablet, a sidebar and a pane on a wide screen. Installing comes later as a PWA of the same site, and
store builds, if ever, by wrapping it in Tauri.

**Instead of.** A separate mobile UI, or React Native.

**Consequences.** Components don't fork; only presentation differs. React Native was ruled out because it would mean
rebuilding every screen without the DOM, and its JavaScript engine can't run the local build's WebAssembly backend.
The Playwright golden paths run at three widths.

## 23. Editing lives in the item; rows only change state

**Context.** The first list put effort, impact, due and state controls in every row. On a phone a row was five lines
tall, and the list read as a form rather than a ranking.

**Decision.** A row is for reading, ordering and changing state: the play button or the done circle, a swipe, and
with a mouse a done button beside play. Everything else is edited in the item, which opens over or beside the list.

**Instead of.** Inline editing of every field in the list, which the requirements first asked for.

**Consequences.** Compact rows that show the ranking and its reasons. The list view rule (product.md, List items
§7) was changed to match. An edit means one tap more, but the item saves each change as it's made, so it costs no
round trip.

## 24. React Aria Components rather than a copied component library

**Context.** Dialogs, sheets, menus, toggle groups, a date picker and a keyboard-navigable list all need accessible,
touch-safe behaviour.

**Decision.** React Aria Components, unstyled, with our Tailwind classes on top.

**Instead of.** shadcn/ui, which copies a component library's worth of Radix-based code into the tree.

**Consequences.** One dependency instead of owned code; touch handled properly (a scroll doesn't fire a press,
focus survives the on-screen keyboard); `GridList` gives the list keyboard navigation and, later, selection for
bulk actions.

## 30. The CLI ships as a Homebrew cask from its own tap, built by a hand-written workflow

**Context.** The only way to get the CLI was `cargo build` from a checkout. People need `brew install` on a Mac and a
download on Linux, and the release has to be repeatable from a tag.

**Decision.** A tag `vX.Y.Z` on main, equal to the workspace version, runs
[`release.yml`](../../.github/workflows/release.yml): three native builds (Apple silicon macOS, and x86_64 and aarch64
Linux), a GitHub Release, and a cask pushed to `bzzzzzz/homebrew-tap`.

- **A cask, not a formula.** Homebrew expects formulas to build from source and prebuilt binaries to ship as casks.
  GoReleaser moved to casks for that reason.
- **A hand-written workflow, not cargo-dist or GoReleaser.** cargo-dist writes formulas, not casks. GoReleaser brings
  Go and zig into a Rust repo. Three native builds are a short workflow, and each binary is smoke-tested where it was
  built.
- **The targets** are the owner's call: Intel macOS, Windows and 32-bit ARM are left out. Intel Macs are on their last
  macOS.
- **Static musl on Linux,** so one file runs on every distribution. The CLI uses rustls and a pure-Rust Secret Service
  client, so nothing needs a system library, and the build fails if the binary stops being static.
- **Unsigned for now.** The cask clears the quarantine flag in its postflight, because Gatekeeper would refuse an
  un-notarized binary. The keychain entry is read through the system's `security` tool, so an upgrade doesn't ask.
  Notarizing later needs an Apple Developer ID and changes neither the cask's name nor the tap.
- **Version-free asset names,** so `releases/latest/download/<name>` stays stable and the user's guide's Linux commands
  never change. The version is in the tag and in the URL path the cask uses.

**Instead of.** A formula built from source, which makes every install compile; a release per binary target with
versioned names; shipping the server binary too, which stays Docker-only.

**Consequences.** A published release's assets are never replaced: a bad release is fixed by a new patch version.
GitHub enforces it (immutable releases), and each archive carries a build provenance attestation that the install
commands check against the release workflow run from a `v*` tag, which only the owner can create. So writing to the
repository isn't enough to change what an install gets.
The tap needs a write deploy key, kept as a secret ([operations.md](../operator/operations.md#releasing-the-cli-and-the-server)).
Release builds use no cache, so they take a few minutes longer.

**Superseded in part** by §40: the server ships as a download too.

## 33. The CLI shares the API's Rust types instead of generating a client

**Context.** The CLI must not hand-write the request and response types (engineering principles, General: one
source of truth).

**Decision.** The types moved from `api` to `crates/api-types`, which has no IO and depends on nothing in the
workspace but `domain`; both `api` and `cli` use it. It keeps the conversions from domain types, and the
conversions from the service layer's views stay in `api` as plain functions. The move was its own commit, with no
change in behaviour, before the CLI's.

**Instead of.** Generating a Rust client from `openapi.json`. The common generators target OpenAPI 3.0 and utoipa
writes 3.1, and sharing the types the spec is generated from is simpler anyway.

**Consequences.** The CLI links `domain` but never the services, the store or the database drivers. A response type
both sides share must read values a newer server adds ([architecture.md](architecture.md#cli), §8).

## 34. The local build is dropped

**Context.** §17 to §19 added a static single-user build: the backend compiled to WebAssembly, on SQLite-wasm in the
browser, published to GitHub Pages. It cost upkeep on every change: a wasm size limit, a second runtime with its own
constraints (no blocking pool, no timer, no clock), Cargo features gating accounts, agents and tracing across the
backend, and a second end-to-end suite.

**Decision.** Remove it, its features and its tests. One build: the server, which one person can run for themselves.

**Instead of.** Keeping it, with its size limit lifted.

**Consequences.** One configuration to build and test. Code may use what the server has: the blocking pool, timers
and `Instant`. Data people kept in the browser build isn't migrated. Supersedes §17, §18 and §19, which described that build and are no longer in this file. §2, §12, §15 and §22
cite the local build in passing and stand on their other reasons.

## 35. A gone blocker is read, not stored; done frees, won't do, became and a move wait for the person

**Context.** Blocked items are hidden from the list. Closing their blocker changed nothing, so work free to go on
stayed out of sight. Moving a blocker to another heap cleared the link, leaving items blocked by nothing.

**Decision.** Closing a blocker as done moves what it blocks in its heap to open, in the same transaction, with an
entry in each item's history. Closing it as won't do or as became (§36), or moving it to another heap, leaves the items blocked and
pointing at it, and they wait for the person. Whether a blocker is gone is read off the item and its blocker (closed,
or in another heap), never stored, so reopening the blocker or moving it back ends the wait with no write. A move
keeps the link across heaps of the team.

**Instead of.** Unblocking on every close, which guesses that refused work no longer matters. Storing a "waits on its
blocker" flag, which every state change, reopen and move would have to keep in step. Clearing the link on a move,
which loses what the item waited for.

**Consequences.** `blocked_by_item_id` can name an item of another heap of the same team, so blockers are read
without a heap scope, while setting one still needs an open item of the same heap. Reopening a done blocker doesn't
block what it freed again. A blocker moved away and then closed as done there doesn't free what it left behind; those
items keep waiting ([architecture.md](architecture.md#cycle-detection-and-locking) §2–3).

## 36. A closed state "became", not an open parent

**Context.** A note that is really several pieces of work has to end somewhere. Left open it stays in the list as
work nobody will do; closed as done it claims work that isn't finished; closed as won't do it says the work won't
happen.

**Decision.** Closing is a third outcome beside done and won't do: **became**, set when items were made from the note.
Each item made from another keeps a link to it, its origin, so the trail runs both ways (From, Became). A note
that became can be reopened within the week like any closed item, and what it became stays.

**Instead of.** Keeping the note open as a parent that waits for its children. That brings a hierarchy of items, with
its own ranking and its own questions of progress: does the parent rank by its children, and when is it done.

**Consequences.** Ranking stays flat: the tasks rank as any other. Nothing tracks "how much of the note is done"; the
note's page lists what it became with their states. A blocker that became leaves what it blocks waiting for the
person, as one closed as won't do does (§35).

## 37. Mail goes out over SMTP, not a provider's HTTP API

**Context.** Resetting a password by mail, confirming an address and changing one all need the server to send mail,
and operators run Upheap on their own infrastructure with whichever provider they already use.

**Decision.** The server speaks plain SMTP through lettre, set by one URL (`MAIL_URL`) and a sender (`MAIL_FROM`).
SMTP always uses TLS, implicit or STARTTLS; there is no cleartext mode.

**Instead of.** A provider's HTTP API such as Resend's or SES's, or several providers behind a trait.

**Consequences.** Switching provider is changing two settings. There are no provider-specific features, such as bounce
webhooks or templates. Cloud Run blocks port 25, so operators use 465 or 587. Delivery problems show up as SMTP errors
in the log.

## 38. External identities are matched by (issuer, subject); an email that matches a local account is refused, not linked

**Context.** A server can have one OpenID Connect provider next to local accounts. A person who signs in through it
for the first time may already have a local account with the same email, and the two have to be told apart.

**Decision.** An identity is the pair of the issuer as configured and the provider's subject, and only that pair
signs a person in. A first sign-in whose verified email belongs to a local account is refused, and the page says to
sign in with that account's password. There is no linking for now. An email alone never links two accounts: whoever
controls an account at the provider, or a provider that doesn't verify emails, could otherwise take over a local
account by choosing its address.

**Instead of.** Linking by email when the provider says it is verified, which trusts every provider's idea of
"verified". Linking after the person proves the local password, which is safe but a flow of its own to build and test.

**Consequences.** A person with both a local account and a provider account can't merge them yet; they sign in with
the one that exists, and a provider user has no password. Changing the configured issuer makes everyone known at the
old one new at the new one, and their emails then clash with their own accounts. A local account whose address was
never confirmed, such as one someone registered under another person's address, blocks that person's provider sign-in
too, until an operator frees the address (`upheap-server user free-address`). We kept the refusal there rather than
hand the address to the provider sign-in: that would trust the provider's "verified" again, and an operator's look
costs little. Only an unconfirmed address can be freed, since a confirmed one was proven by its owner. An account
made while the server had no mail counts as confirmed, so on such a server it can't be freed and keeps blocking the
provider sign-in for its address; the operator settles it with whoever holds the account. The identity table keys on the issuer string, so it must be kept exactly as the provider names itself ([architecture.md](architecture.md#authentication-and-authorization)
§3).

## 39. Machines without a browser sign in with a personal token, not a device code

**Context.** The CLI signs in through the browser and keeps rotating OAuth tokens in the keychain. A machine with
neither, such as a cloud session, a container or CI, can't, and a refresh token can't be copied there: it rotates, and a
reused one revokes the whole sign-in.

**Decision.** A person makes a personal token in the web app and gives it to the machine in `UPHEAP_TOKEN`. The token
never rotates, is stored hashed and shown once, and ends when it expires or the person revokes it. The CLI uses it
before the keychain.

**Instead of.** A device-code flow (RFC 8628), where the machine shows a code and the person approves it in a browser
elsewhere. Its tokens are still OAuth tokens: they rotate, so the machine needs somewhere to keep the new pair and a
second process using the same sign-in revokes the first.

**Consequences.** The machine holds a long-lived secret that the person manages: it works until revoked or expired,
and a password change or reset revokes it. A token has all of its person's permissions, as a command-line sign-in has;
a narrower one would need scopes first. Making a token is done in the web app only, so a token can't make another.

## 40. The server ships as a prebuilt download on the release too, not in Homebrew

**Context.** §30 kept the server Docker-only. Running one without Docker meant a source build: npm for the web app,
then cargo. Self-hosting on a plain machine needs a file to download and run.

**Decision.** The release workflow of §30 also builds `upheap-server`, with the web app embedded, for the same three
targets, and publishes `upheap-server-<target>.tar.gz` next to the CLI's archives, in the same `SHA256SUMS`. Static
musl on Linux, as for the CLI. The Homebrew cask installs only the CLI.

**Instead of.** Docker-only (§30), which leaves a source build as the only other way. A cask or formula for the server
too, which puts a service on the machines of people who only want the client.

**Consequences.** The server's archive names are public download URLs for good, like the CLI's. Every release builds
the web app and runs the server once per target in its smoke test, so a server that doesn't start on a platform fails
the release before anything is published.

## 41. A group-managed team's sync can remove its last admin; the operator makes a new one

**Context.** A team can be mapped to groups of the identity provider, and each sign-in through the provider then adds
the person to it or takes them out by their groups. Every other change to a team's members refuses to leave it with
no admin (product.md, Teams §8), but a sync has nobody to refuse: the provider has already said the person is out,
and they are signing in.

**Decision.** A sync takes the person out whatever their role, the last admin included, and the team can then have no
admin. Its members keep working in its heaps. The operator makes a member admin with a server command
(`upheap-server team make-admin`), which opens the database like `user reset-link` does. Hand changes keep the rule:
an admin still can't demote or remove the last admin, or leave as one.

**Instead of.** Keeping the last admin in the team against the provider, which lets someone who left the
organisation keep administering its team. Refusing the whole sign-in, which locks a person out of all their teams
over one. Promoting another member automatically, which hands the admin role to whoever happens to be next, and a
group never gives the admin role.

**Consequences.** Code that assumed a shared team always has an admin must not: the Team page says when one is
missing, and the admin-only actions wait for the operator. Removing the map later leaves the team as it is, with or
without an admin, so `make-admin` works on any shared team.

## 42. With SCIM set up, the provider's pushes decide a person's groups, at a SCIM endpoint of their own

**Context.** Group-managed teams learn a person's groups from the ID token at sign-in (§41). SCIM lets the provider
push the same groups whenever they change, so there can be two answers, and the provider needs a URL and a format it
already speaks.

**Decision.** With a SCIM token set, a person the provider has pushed is synced from the pushed record, at each push
and at sign-in; the token's groups count only for someone with no pushed record, and for a team the provider hasn't
pushed every group of. The endpoints live at `/scim/v2`, answer in SCIM's own JSON and errors, and are not part of
`openapi.json`. A pushed user is linked to an account by `externalId` as the OIDC subject, never by email, and a push
never makes an account.

**Instead of.** Applying the token and the pushes each as they come, which makes the outcome depend on timing.
Putting SCIM under `/api/v1` in Upheap's own shapes, which no provider speaks. Making an account for each pushed
user, which would need a username Upheap can't ask for.

**Consequences.** The SCIM URL is configured at every provider, so it can't move without breaking their setups. A
provider whose `sub` SCIM can't carry, as Entra ID's pairwise `sub`, is linked through another claim of the ID token
(`UPHEAP_OIDC_SUBJECT_CLAIM`, `oid` for Entra).

## 43. An item moves to another team with its rows; its history stays where it was recorded

**Context.** People with heaps in several teams need to move an item between them. A team's log, links and names are
read by its members only, so a move across teams has to say what each team sees of the item afterwards. A move
within a team needs none of this: both heaps are read by the same people.

**Decision.** Whoever may edit items in both heaps may move an item between them, across teams as within one, a
personal team included. The item takes its own rows: context, steps, questions, comments, its turn and runs. Its
tags and values carry over by name, as within a team, the target team's tags included; the rest are dropped. The
audit entries stay in the team they were recorded in, and are never copied. The move writes two: one in the heap it
left, which says the item left the team without naming where, and one in the heap it went to, which says it came
from another team without naming which. An item's History reads its entries from every team the reader is a member
of, so someone in both teams sees the whole trail and someone in one sees that team's part. The old team keeps its
entries and nothing else: the item answers `404` there, and its log names the item by the title it had when it left.
Links that cross the teams stay stored and are shown only to a reader who can view the other end: an item that
waited for the moved one keeps it as its blocker and waits for the person (§35), shown only as moved out of the
team; an origin, a Became item or step stays linked. The item's own blocker is dropped, as within a team. A turn
stays when its person may edit items in the target heap, and is taken back otherwise. A note that heaps were made from,
archived ones included, moves only within its team, since a run's `became` defines the tasks in those heaps.

**Instead of.** Copying the history into the new team, which hands the new team what the old one wrote, comments
and edits included, and names that team's tags and people. Moving the history with the item, which takes from the
old team a record it already had. Clearing the links that cross teams, which loses what an item waited for (§35)
and what a note became (§36). Refusing a move across teams, which leaves people retyping items.

**Consequences.** `audit_log` rows of one entity can sit in several teams, and History is the one read that joins
them, per reader. A name shown in a team's log is the item's current one only while it is in that team. Readers
that resolve a link to an item (a blocker, an origin, Became) check that the reader may view its heap now, not that
it is in the same team. The checks that a move stays in its team go: the target heap is one the caller may edit
items in, and a heap they can't see is refused as missing.

## 44. Team tags belong to the team: one row, used by every heap

**Context.** A team with several heaps made the same tag again in each, and the copies drifted apart in name and
meaning. Until then every resource resolved to its team through a heap, and a tag was one heap's.

**Decision.** A tag is owned by a heap or by its team. A team tag is one row in `tags` with `team_id` set, put on
items in any heap of the team, and renamed or described once for all of them. In a heap, a name is one tag: no heap
tag shares a name with a team tag of its team. A team tag that takes a name heap tags of the team have merges them
into it, in every heap, archived ones and closed items included, once the caller has confirmed what it reaches. A
merged heap tag keeps its row, marked merged, so history from before reads as it was. A team tag is the first
resource a team owns beside its heaps and members.

**Instead of.** Copying a tag into each heap and keeping the copies in step, which multiplies every rename and still
lets them drift. Tags owned by the team alone, with no heap tags, which takes from a heap the tags only it needs.
Refusing a team tag whose name heap tags have, which leaves a team that already drifted no way back to one tag.

**Consequences.** Resource scoping has a team-level resource: a tag ID is checked against the heap's tags, its own
and its team's. A team tag write locks every heap of the team, and a merge writes items, parameter links, saved
views and tag orders in all of them in one transaction. A team tag's history is the team's, not a heap's. A merge
can't be undone: there is no demoting a team tag back to heap tags.

## 45. Team parameters belong to the team; each heap opts in and keeps its own weight

**Context.** A team that ranks every project by the same thing, such as a customer tier, defined that parameter again
in each heap, and the copies drifted apart in name and options. Team tags (44) had already given a team a resource of
its own. A parameter also carries a weight, which is part of one heap's ranking policy.

**Decision.** A parameter is owned by a heap or by its team. A team parameter is one row in `parameters` with
`team_id` set, whose name, options and their order are edited once for every heap. A heap chooses which of its team's
parameters to use, and its use of one, with the heap's weight for it, is a row of its own in `heap_parameters`. A heap
that doesn't use a team parameter doesn't show it: no values, filters, sorts or ranking. A heap parameter and a team
parameter of the team never share a name.

**Instead of.** A copy of the parameter in each heap kept in step, which multiplies every edit and still lets the
copies drift. One weight on the team parameter, which takes from each heap its own say in what counts most. Every heap
getting every team parameter, which puts a parameter in the ranking and on the items of heaps that never asked for it.

**Consequences.** The weight can't live on the parameter, so the store reads a heap's parameters as its own plus the
team parameters it uses, with the heap's weight in place, and everything that reads a heap's parameters (ranking,
filters, saved views, moves) is unchanged. A heap stopping its use is refused while its open items hold a value, and a
team parameter or one of its options is archived across every heap of the team, so a team parameter write locks every
heap of the team as a team tag write does.

## 46. A heap parameter becomes the team's in place, and same-named ones merge into it

**Context.** A team that defined the same parameter in several heaps (such as a customer tier) had no way to move to
one team parameter (45): the name rule refused a team parameter with a heap parameter's name, and the heap ones could
only be archived once no open item held a value for them. Team tags (44) already merged.

**Decision.** An admin makes one heap parameter the team's, and it keeps its row and ID, so its own heap's items, views
and history stay as they are. Every other live heap parameter of the team with the same name, ignoring case, merges into
it: its options match by label, those with no match are added, so nothing is dropped, items keep their values on the
matched options, each heap keeps its weight in its use row, and the merged parameter is archived. The admin confirms
what it reaches first.

**Instead of.** Making a new team parameter and archiving the heap ones, which needs the heap ones emptied of open
items first and leaves the new one with no values. Refusing, which leaves a team that already drifted no way to one
parameter.

**Consequences.** It can't be undone: there is no demoting a team parameter to heap parameters. Tag links carry
over as each heap's own links, so suggestions stay where they were. Rankings can shift in a heap whose options were
in another order, since the options now follow the team parameter's order.

## 47. The operator is a role on an account, granted only by a server command

**Context.** The operator manages accounts (reset links, confirmations, making a team admin, 41) only from a shell
on the server, because the web app has no site-wide role: roles exist per team, and the app only checks that someone
is signed in. Pages for the operator (listing accounts, deactivating a local one, making a reset link) need to know
who may use them.

**Decision.** An account is an operator when it holds the operator role, stored in the database. Only a server
command grants or removes it (`upheap-server user make-operator` and `user remove-operator`), which opens the
database as `team make-admin` does; nothing in the API or the web app can. Each grant and removal is audited and
shows in the account's history. The API refuses an operator endpoint to anyone else.

**Instead of.** A setting that lists the operators' usernames or emails, which needs no new data but takes a restart
to change and leaves no record of who was made one, or when. Letting an operator grant the role from the web app,
which turns one stolen session into a way to make more operators.

**Consequences.** Becoming an operator still takes a shell on the server, once; everything after that can be done
signed in. A server with no operator works as before, from the shell. Removing the role ends nothing else: the
account and its sign-ins stay.

## 48. An item placed by hand keeps a multiplier on its score, not a stored position

**Context.** People need to move an item up or down without changing a field that isn't wrong (product.md,
Priority §8). The order is computed from item data and time and never stored (1).

**Decision.** A placed item stores one positive multiplier, worked out on the drop so the item lands between its new
neighbours, and applied to its score in every ranking. It doesn't fade; it stays until the item is placed again or
reset. It counts for everyone in the heap.

**Instead of.** Shifting the time the item ages from, which reuses the age factor but needs huge shifts for slow
needs such as ideas. A stored constraint ("just below X"), which keeps an exact order but brings chains, cycles and
the question of what happens when X closes. A personal order per person, which splits the team's one ranking and
leaves agents without an order to follow.

**Consequences.** The ranking stays a deterministic function of stored data and time, with no order to keep in step.
A placed item can drift a place or two as others age; placing it again fixes that. The number is never shown, so a
client can't put an earlier multiplier back exactly: Undo places the item next to its former neighbour instead.

## 49. A note, a task and a reminder are one item type with a kind, changed in place

**Context.** Work arrives as a thought, becomes defined work, and sometimes starts as something to come back to on a
date (product.md, Notes, tasks and reminders). The three had to be ranked together and to turn into each other.

**Decision.** One item type with a kind. A note that becomes a task is the same row: it keeps its key, its age and
its history.

**Instead of.** Three types, with a new item made at each move. That loses the age, which the ranking counts, and
breaks every link to the note.

**Consequences.** One ranking covers everything, and every list, filter and API shape handles one type. What only
one kind has (a task's steps, a reminder's date) hangs off the item and is empty for the others. Splitting the
types later would mean new keys for existing items.

## 50. Agents act as the person, not as accounts of their own

**Context.** An agent reads contexts and writes to items through the command-line client, on the person's machine
(product.md, The agent loop).

**Decision.** An agent uses the person's own sign-in. What it writes is marked by the run it was written in, and a
run may write only its own item and what it makes from it.

**Instead of.** Accounts for agents, with sign-up, team membership and permissions of their own.

**Consequences.** Nothing to set up or grant, and a person can't lose track of what "their" agent may reach: it is
never more than they can. In a shared heap an agent's change reads as its member's, marked as made in a run. Giving
agents accounts later would change who the audit log names.

## 51. Turns and runs are stored, not derived from the audit log

**Context.** The queue, the claim, a run's cost and the page of what agents did all need to know which items are
with an agent, which go an agent is having at one, and how each ended.

**Decision.** A turn (an item handed to an agent) and a run (one go at a turn) are rows of their own, never deleted,
written beside the audit entries of what happened.

**Instead of.** Reading them back from the audit log, which records the same events.

**Consequences.** The queue and the claim are plain queries under the heap lock, and a run carries what the log has
no place for: its heartbeat, its cost, its tool and model. Two records of one event have to agree, which holds
because both are written in one transaction.

## 52. Heaps are compared by score times a priority the person sets

**Context.** A person with several heaps needs one order across them: for all their items, for what waits for them
and for the agents' queue (product.md, Heaps §6).

**Decision.** An item's score in its own heap, times a number from 1 to 10 the person gives that heap, theirs alone.

**Instead of.** Taking heaps in a fixed order, or one agent loop per heap, either of which starves every heap but
the first or leaves the person to split their attention by hand.

**Consequences.** The top of every heap gets attention, and one number moves a heap. It assumes scores from
different heaps can be compared as they are, which holds while heaps keep similar factor weights. A heap with
unusual weights or many custom parameters sits higher or lower than it should, and its priority is the correction.

## 53. Heaps form a tree of groups; each keeps its own list

**Context.** A project grows out of a heap, or a note becomes a heap, and related heaps have nowhere to sit together.

**Decision.** A heap can sit under another heap of the same team, at any depth. The tree only groups heaps and
navigates between them: each heap keeps its own ranking, tags, parameters and list.

**Instead of.** A parent that ranks its descendants' items, a roll-up of the whole subtree; or a hierarchy of items,
which §36 rejected for the same reason.

**Consequences.** A roll-up mixes heaps with different weights, tags and parameters into one order that no policy
describes. With a tree that only groups, nothing about ranking changes, and a heap moves under another without
touching its items. (56 adds a merge of the direct children's items that each person can choose to see.)

## 54. A document comment is anchored to a block by a key made from a hash of its text

**Context.** A document is published in versions and reviewed passage by passage, so a comment must say where it is, and
the agent that wrote the document reads it back by that place.

**Decision.** A block of a version has a key, a hash of its text, stored when the version is published. A comment
names a version and a block key. A block whose text didn't change has the same key in the next version, so its comments
show there; an edited block has a new key, and its comments stay on the version they were made on, listed apart.

**Instead of.** Anchors to words or a selection, keys the agent writes into the Markdown, or matching an edited block to
its predecessor by similarity so that comments follow it.

**Consequences.** Nothing guesses where a comment went, and a comment's anchor never moves, even if the Markdown parser
changes (the blocks' places are stored too). An edit to a block leaves its comments behind on the earlier version, to be
read there. Stored anchors depend on the hash and the key's form, so changing either means keeping both.

## 55. A document's images are stored in the database, by item and hash of their bytes

**Context.** Documents carry images (mockups, screenshots), and the server runs on hosts with no lasting disk.

**Decision.** An image is uploaded to an item and stored in the database, named by the SHA-256 of its bytes. A
document's source names it `image:<sha256>`. The operator limits an image's size and how many a version names.

**Instead of.** Files on the server's disk or in an object store; images sent inside the version's request, or named
per version.

**Consequences.** One backup holds everything, and it works on every host the server runs on today. The limits keep
the database's size sane. An unchanged image keeps its block's key across versions, and a source read back with
`doc show` publishes again with no upload. Moving the bytes to a disk or an object store later is a migration of every
stored image. Uploads no version names stay until the operator removes them with the command.

## 56. A heap's list can include its direct children's items, by each person's choice

**Context.** Since 53, related heaps sit in a tree. Seeing what's next across a project and the heaps under it means
opening each one, or using the list across all heaps, which mixes in every other heap too.

**Decision.** A field of the list view adds the items of a heap's active direct children to its list, merged by the
rule of 52: score in its own heap times the person's heap priority. It is off unless the person chooses it in a
view; nothing is stored per person. The tree itself still only groups, and each heap keeps its own ranking.

**Instead of.** A parent that always ranks its subtree, which 53 rejected; or a heap setting that turns the merge on
for everyone in the heap.

**Consequences.** The merge takes on 52's assumption that scores compare across heaps, with the person's heap
priorities as the correction, and no new ranking rule. A filter on the parent's own tag or parameter matches nothing
in the children. Heaps further down are left out.

## 57. HTML blocks run in an opaque-origin sandbox on the same host, not on a separate origin

**Context.** Agents write mockups and widgets as HTML, and teammates need to use them in the document, with hover, tabs
and a phone's width. What an agent writes must never act as the reader, and a script in it must not send data out: it
can over WebRTC, and no CSP directive or sandbox flag stops that in any browser tested (Chromium, WebKit).

**Decision.** An `html` fence is served from its own API address with `Content-Security-Policy: sandbox allow-scripts`
and no loads but `data:` images, and the document page frames it in `<iframe sandbox="allow-scripts">`. The page has an
opaque origin: no cookies or storage, no calls as the reader, no reach into the app. The block's own scripts don't
run: the policy allows only Upheap's height script, by its hash. Interaction comes from CSS only (`:hover`,
`:checked`, `<details>`).

**Instead of.** A separate origin that the operator sets up, which is stronger against browser bugs and side channels,
but every operator would need a second DNS name and certificate. `srcdoc`, which has no policy of its own. Serving the
block's address to a tab as well, which would let the block navigate the tab to any site with what the reader typed:
the address answers frames only, and the full-width view is a page of the app that frames it.

**Consequences.** Isolation rests on the browser's sandbox and CSP, with no second line of defence behind a flaw in
either. Mockups lose JavaScript interactivity. Nothing to set up, except that a reverse proxy leaves `/api/v1/` headers
alone. If scripts are ever wanted back, a separate origin is the answer, with a way to stop WebRTC; moving to it changes
only the address the frame loads.

## 58. Every team has one root heap, marked by having no parent

**Context.** A team could have many top-level heaps, and a new team had none, so nothing was the team's one home heap or
the one parent of its tree.

**Decision.** Every team has exactly one root heap: its only heap with no parent, named after the team (a personal
team's is "Personal"), with the team's slug where it is free, and every other heap sits under it. The service keeps it
one: `create_team` makes the root, no write clears a heap's parent, and the root can't be renamed or archived on its
own.

**Instead of.** A `teams.root_heap_id`, or a flag column on heaps.

**Consequences.** There is no circular reference between teams and heaps, and one fact lives in one place. Because no
heap but the root lacks a parent, "no parent" is exact. A partial unique index for one root per team isn't portable
across SQLite, MySQL and Postgres, so the service keeps it, and an older server run on the migrated data could make
top-level heaps again with nothing to repair them.

## 59. An agent is named by its host, and falls back to the default set

**Context.** One person runs loops on several hosts and wants each to take work from its own heaps. Until now a
person's agent was every run under their sign-in, with one set of heaps.

**Decision.** There is one agent per person and name, the host name the CLI sends, made by its first claim. An agent
with no own heaps takes work from the person's default set. Turns are still held by the person: any agent whose
working set reaches the heap may take it.

**Instead of.** One shared set per person, as before; or nothing until a heap is assigned to an agent.

**Consequences.** Existing loops keep working with no name and no setup. A send checks the person's reach (the default
set and every agent's own heaps), not one agent.

## 60. The owner's pull requests merge and deploy once CI passes, with no review

**Context.** One person builds Upheap, often through coding agents that work under that person's GitHub login. Branch
protection on `main` requires CI but no approving review, and the auto-merge workflow turns auto-merge on for every
ready pull request the owner opens from a branch of this repository. A merge to `main` deploys to production, where
the server holds the database, and changes the plugin's skills, which every plugin user's Claude Code fetches from
`main` and runs with that user's own shell and credentials. So a pull request an agent opens or marks ready under the
owner's login reaches production and every plugin user without a person reading it.

**Decision.** Keep it that way: the owner's pull requests, including the ones an agent opens, merge and deploy once CI
passes, with no review required. The reason is speed on a one-person project: a required review would put the owner
in front of every merge, where most changes are small and already checked by CI.

**Instead of.** A label the owner applies by hand before auto-merge turns on; a required approval from a second
account or an approvals bot; or auto-merge with the plugin, release, packaging and lockfile paths left out.

**Consequences.** Production and every plugin user get a change nobody read, and CI runs code the pull request
controls, so a passing CI only proves that what the pull request chose to run passed. What still guards a merge: the
token that enables auto-merge can't merge a change to a workflow file, so those are merged by hand; every required
check must pass; and a pull request that changes the root `Cargo.toml` or `Cargo.lock` runs the MySQL and Postgres
suites too, so a database driver bump can't merge on SQLite alone (narrowing decision 12). Serving the plugin from a
release instead of `main` would take plugin users out of this path. Revisit this when a second person works on the
repository, or when agents run with less supervision than they do now.

## 61. A run's knowledge is reviewed on the person's machine, after the run

**Context.** What a run learned, and the wrong turns it took, are worth keeping as tasks. Upheap runs no model, and
a run's transcript never leaves the person's machine, so the server can't read it.

**Decision.** The review is a second pass of the person's own tool, started by `work run` after the run ends. It
writes through a grant tied to the ended run: once, within an hour of the run's end, items only, for 30 minutes.

**Instead of.** The server reading logs, which it doesn't have; a review run as its own turn on the server; or only
the working agent noting what it learned, which is lost when a run fails and admits no wrong turns.

**Consequences.** Reviews happen only where `work run` runs. A review's cost is the person's, recorded on the run.
Heap contexts stay admin-only, so the review proposes changes to them as tasks; repository knowledge becomes a docs
pull request only under `--root`, where the loop gives the review worktrees of the item's clones, and a task
otherwise.

## 62. Scheduled work runs from one tick a scheduler calls

**Context.** Syncing with Jira needs work between requests, and Cloud Run pauses the CPU between them (decision 20), so
the only trigger there is Cloud Scheduler calling an endpoint. The server has to run on a plain host too, where a
timer is the natural trigger.

**Decision.** One endpoint, `POST /internal/tick`, runs every job of a list the server owns, and an optional timer in
the server calls the same function. Each job is taken with a lease on its row in `tick_jobs`, so two ticks never run
a job twice, and a job that wants to run less often than the tick decides that itself.

**Instead of.** A scheduler job and an endpoint for each task, which puts the list of tasks and their cadence in the
operator's cloud project, where adding a task needs a deploy and a gcloud command; or doing the work during requests,
which makes a person's request pay for it and runs nothing when nobody is using the server.

**Consequences.** The operator sets up one scheduler job, and without it no scheduled work runs. The cadence of every
job is at most the tick's. A job killed midway is taken again once its lease, its time budget and a minute, ends.

## 63. The Jira sync runs on the server from an outbox, with one Jira account from a deployment secret

**Context.** A heap can be mirrored into a Jira epic so colleagues see the work and its progress there. Something
has to hold the Jira credentials, notice every change to an item, and call Jira, and Jira can be slow or down.

**Decision.** The server does it. Every audit entry about an item in a linked heap marks the item in an outbox,
inside the same transaction, from the one function that writes audit entries, so no use case can forget to. The
tick's Jira job pushes the marked items: it makes or edits the issue, moves its status by category, and deletes the
mark if nothing changed it meanwhile. The credentials are one Jira account's email and API token from the
deployment's secrets, and one configured person, the Jira owner, is the only one who can link.

**Instead of.** A sync run by the CLI on the person's machine, which stops when the laptop closes and can't be seen by
the heap's other members. A token each person sends for the server to store and encrypt, which puts a secret in the
database and needs a key to manage. Calling Jira during the request, which makes a request wait on Jira, fails an
Upheap write when Jira is down, and can't be trusted on Cloud Run, which pauses the CPU once a response is sent.

**Consequences.** A change reaches Jira within a tick, never during the request, and a change the transaction rolls
back is never sent. One Jira account and one owner per server; a redeploy changes the token. The job lease is the only
lock, so a pass runs once at a time. A failing item is tried five times, then left until it changes again, with its
error shown on the link. The Jira calls for one pass are cut off inside the tick's budget and the rest wait.
