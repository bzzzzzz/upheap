# Jira sync: mirror a heap into a Jira Cloud epic

The operator gives the server a Jira Cloud account, and the person it belongs to links chosen heaps to an epic each, so colleagues see the
work and its progress in Jira while the planning stays in Upheap. The server makes each item a child issue of the
epic and keeps it current. Two things come back from Jira: new comments, and edits to an issue's description. It
comes in five stages. The main risk is converting text between Markdown and Jira's document format (ADF) without
each pass rewriting the other side.

**Why on the server.** The mirror keeps working when the person's laptop is closed. The server sees every change when
it's made, in the same transaction, instead of reading the audit log after the fact. Its writes can be marked as the
sync's in the audit log. And the link and its health are visible to the heap's members, not only on one machine.

## Design

**What changes in the server's rules.** Today the server calls only the mail server and the sign-in provider, and
does no work between requests (decision 20). The sync adds Jira as a third outside service, and its work between
requests is started by a timer from outside, which decision 20 already names as the way: "any timer would have to
be Cloud Scheduler calling an endpoint". product.md's "Upheap stores the pointers and doesn't fetch what they point
at" gets one exception: a heap mirrored to Jira (see Decisions).

**The feature is off unless the operator turns it on.** Four settings turn it on, set together or not at all (the
server stops at startup naming the one that is missing, as the `UPHEAP_OIDC_*` settings do):

- `UPHEAP_JIRA_SITE`: the Jira Cloud address, `https://<name>.atlassian.net`.
- `UPHEAP_JIRA_EMAIL` and `UPHEAP_JIRA_API_TOKEN`: the Jira account's email and an API token made for it at
  id.atlassian.com. On Cloud Run the token is a Secret Manager secret put on the service with
  `--update-secrets=UPHEAP_JIRA_API_TOKEN=upheap-jira-token:latest`, readable only by the runtime service account,
  as the database URL already is. Upheap never stores it, never returns it and never logs it.
- `UPHEAP_JIRA_OWNER`: the Upheap account (its email) the Jira account belongs to. The sync acts for this person
  (below).

It also needs the tick (below): with Jira set but neither `UPHEAP_TICK_TOKEN` nor `UPHEAP_TICK_INTERVAL_SECS`, the server
stops at startup. Without the Jira settings, the Jira endpoints answer `404` and the CLI says the server has no Jira
sync. The server doesn't call Jira at startup, so a cold start never waits on it; the first tick checks the account
with `GET /rest/api/3/myself` and records the result, which `upheap jira status` shows. Changing the token is a new
secret version and a redeploy. The operator docs say how to make the token and the secret and set up the scheduler.

**Who may link:** only `UPHEAP_JIRA_OWNER`, and only on a heap they are an admin of.
The Jira account is theirs, so nobody else can make it write in Jira. A server with several people who each want
their own Jira account is left out of this version.

**Linking a heap to an epic.** `upheap jira link <heap> <epic-key>` checks with the server's Jira account that the epic exists
and is an epic, and stores the link on the server: heap, epic key and ID, project, and issue type for new children
(`Task`, or `--issue-type`). A heap has at most one link. The heap
answers with its link, so every member sees it in `upheap heap show` and on the heap's page, in the list of the
heap's links, as an entry that opens the epic: this follows the existing links pattern.
`upheap jira unlink <heap>` stops the mirror; the Jira issues stay as they are. Linking and unlinking are audited as
heap changes.

**Whose name the sync acts in.** `UPHEAP_JIRA_OWNER`, as agents act for their person (decision 50). Their access is
checked on every pass: if they leave the team or stop being an admin of the heap, the pass skips the link and records
`the owner lost access to the heap` as its last error, until they have access again, or an admin unlinks it. Its rows
are left out of the pass's read, so they can't take the place of another heap's. In Jira, every write is by the
configured Jira account. In Upheap, every write the sync makes is recorded under the owner with a mark that it came
from Jira (a `source` column on the audit entry, `jira`, beside `run_id`), and shows as "<owner>, from Jira".

**State lives in the database.** New tables (names are the spec's; the migration settles them):

- `jira_account`: one row for the server's Jira account: the Jira account ID and name the last check found, when it
  ran, and its result (no token).
- `jira_heap_links`: heap, who linked it, epic key and ID, project, issue type, the time of the last finished pass
  and the last error, when it was unlinked (the row stays, and linking again revives it), and the Jira `updated` time
  the last poll read up to. It has no state of its own beyond that: an owner who lost access or a Jira refusal shows
  as the last error or in the account check.
- `jira_issue_links`: item, issue key and ID, the hash of the description the sync last wrote, the hash of the
  item's context at that time, and whether the item has left the heap.
- `jira_comment_links`: Upheap comment ↔ Jira comment ID, and which way it went, so neither side's copy is sent
  back.
- `tick_jobs`: one row per scheduled job (`jira` is the first), holding only its lease (below). Generic, so the next
  scheduled job's migration adds a row, not a table.
- `jira_outbox`: items that changed since the last push, one row per item (inserted or touched), with its attempts.
  There is no per-row lease: the job's lease is the only lock.

None of these is deleted with the item, which is never deleted anyway. Unlinking sets `unlinked_at` on the heap's link
row and keeps the issue links, so linking the same heap again, to any epic, picks the issues up instead of making
duplicates. Linking again to the epic and issue type the heap has writes no audit entry, and still marks its open
items, which also gives the items that stopped after five failed attempts a fresh start.

**Upheap → Jira: the outbox.** Every use case that changes an item in a linked heap (its fields, context, state,
tags, steps, comments, a move out of the heap) upserts the item's row in `jira_outbox`, in the same transaction as
the change and its audit entry. So a change is never lost, and a change the transaction rolls back is never sent.
The audit insert in the store crate does it, on one condition: the entry is about an item that has a heap, and the heap
is linked. A new use case can't forget it, because every change is audited.

**The tick: one for every scheduled job.** `POST /internal/tick`, with `Authorization: Bearer <UPHEAP_TICK_TOKEN>`,
outside `/api/v1` and `openapi.json`, like `/scim/v2`. Cloud Scheduler calls it every minute; it is the server's one
outside timer, so a later scheduled job (a reminder digest, a clean-up) registers with it instead of needing another
scheduler job. A server that runs as a long-lived process (the Docker image) can instead set
`UPHEAP_TICK_INTERVAL_SECS=60` and run the same tick on an in-process timer. `UPHEAP_TICK_TOKEN` is at least 32
characters, a secret like `UPHEAP_SCIM_TOKEN`; unset, the endpoint answers `404`.

The tick knows a list of jobs, each a function with a name and a time budget. On each call it runs every job, one
after another (a job that wants a slower cadence decides that itself, as the Jira account check does), each under a lease on its `tick_jobs` row
(a conditional `UPDATE ... SET leased_until = ? WHERE leased_until < now`, portable across the three databases,
decision 12), so two instances or overlapping ticks never run the same job at once. A job that fails or runs over
its budget is logged and doesn't stop the others. The tick answers `200` with each job's outcome, so the
scheduler's log shows it. The jobs share about 40 seconds, under Cloud Run's request timeout.

**The Jira job**, on each tick:

1. Reads up to N outbox rows that have fewer than five attempts, oldest first.
2. For each item: reads it, creates its issue or updates it, writing only the fields that differ from what Jira
   has, so an unchanged item makes no Jira write. Then deletes the outbox row if nothing changed it meanwhile (its
   `changed_at` is compared), or counts the attempt when the push failed.
3. For each active link, polls the epic: `parent = PROJ-12 AND updated >= "-<N>m"`, a relative date reaching a few
   minutes past the last poll, and for each issue updated, brings back what is new (pieces 4 and 5).
4. Stops starting new work when its budget is spent, and leaves the rest for the next tick.

Jira's `429` with `Retry-After` pauses the Jira job until then. A `401` stops the job until the next deploy or the
next account check (every tick while refused; every 10 minutes while good), and every link shows
`refused: Jira refused the token`. A network failure, a timeout or a `5xx` ends the pass the same way and counts
against no item. A refusal about one item (any other `4xx`, `403` included) is recorded as the link's last error and
counts an attempt; an item with five failed attempts is skipped, with its error shown, until it changes again.
Nothing is mailed in this version: `upheap jira status` shows the Jira account
and its last check, and each link's state, last pass and last error, and so does the heap's link entry.

**Field mapping (Upheap → Jira):**

| Upheap | Jira |
| --- | --- |
| title | summary |
| context (Markdown) | description (ADF), followed by a section the sync generates (below) |
| state open | a transition to a status in the `To Do` category |
| in progress, blocked | a transition to the `In Progress` category; blocked adds a line with the reason |
| done, won't do, became | a transition to the `Done` category, with resolution `Done` / `Won't Do` when the transition screen has a resolution field |
| need idea / nice to have / expected / critical | priority Lowest / Low / Medium / Highest, by name |
| exact deadline | due date |
| tags | labels (spaces become `-`) |
| effort, impact, loose due, steps | lines in the generated section; steps as a checklist |
| comments | comments, each starting with the Upheap author ("Ada Lovelace", "Ada Lovelace's agent") |
| — | a link back to the Upheap item, in the generated section |

Transitions are chosen by the target status's **category**, not its name, so the sync works with any workflow. A
field the project's edit screen doesn't have (priority, due date, labels) is skipped, and the link's last error says so.
The generated section sits after a rule, under a fixed heading (`Synced from Upheap`), and is cut off before a
description is compared or brought back. The priority names are a setting on the link (`--priority-map`), for
projects that rename them.

A field is found missing by trying: when Jira refuses a write with a `400` that names only the priority, due date or
labels, the pass sends the write again without those fields and counts the item as pushed. What Jira said is a
warning: at the end of the pass it becomes the link's last error only if no item of the heap is failing, so it never
hides a real failure, and it counts no attempt. No call asks the project's screens in advance. Dates (the due date,
a loose due time in the section) use the time zone of the request that linked the heap, stored on the link, UTC when
it sent none.

**What comes back (Jira → Upheap):**

- **Comments.** A Jira comment the sync didn't create, and hasn't copied yet, becomes an Upheap comment:
  "**From Jira, <author>** (PROJ-34): <text as Markdown>", written under the owner with the Jira mark.
  `jira_comment_links` records it, so it isn't sent back. Edited and deleted Jira comments aren't mirrored,
  because Upheap comments are append-only.
- **Description.** A Jira edit is seen when the hash of the description (without the generated section) no longer
  matches the hash the sync wrote. Then:
  - If the item's context hash still matches the one stored at the last write, the context is replaced with the
    Jira text converted to Markdown, recorded as an edit from Jira by the Jira author's name.
  - If both changed, Upheap keeps its context, the Jira text goes into a comment on the item ("Jira description
    edited by X, not applied because the context changed here too:"), and the next push overwrites Jira's
    description with Upheap's.
  - While the item is held by an agent's turn, the context write waits for a later tick (the server checks the
    open turn the way `ensure_not_held` does). Comments still come in: the sync writes as the owner, and the
    item's person may comment on a held item (on a team heap where the owner isn't the item's person, the comment waits
    too).

**What it never does.** It never creates Upheap items from Jira issues, never changes an Upheap field other than the
context, and never deletes anything on either side. An item moved out of the heap gets a last comment on its issue
("moved out of the synced heap") and stops syncing. An issue deleted in Jira is marked gone; its item is not
re-created in Jira. Items already closed when a heap is first linked aren't created in Jira. Questions, documents
and runs aren't mirrored. A child issue under the epic that the sync didn't make is left alone.

**Interfaces.**

- API, under `/api/v1`: `GET /jira` (the account's site, name and last check, and whether the caller may link);
  `PUT /heaps/{heap}/jira`, `DELETE` it; the
  heap's response gains `jira_link` (epic key, address, last pass, last error) when it has one.
- CLI: `upheap jira status | link | unlink`, and `upheap jira sync <heap>`, which asks the
  server to run the whole Jira job now and prints what it did (useful for a first link and for testing).
- Web: the heap's link entry for the epic, with its last pass and error. Linking is CLI-only in this version.

## Stages

Each stage is one pull request, shipped alone.

1. **The tick and the Jira account.** The generic tick: `/internal/tick`, `UPHEAP_TICK_TOKEN`, `UPHEAP_TICK_INTERVAL_SECS`,
   `tick_jobs` and the job list, with no job but the Jira account check. The `crates/jira` client (basic auth, retry
   on `429` with `Retry-After`, errors that name the Jira field or status; depends on nothing in the workspace, like
   `crates/mail`). The four Jira settings, `jira_account`, `GET /jira` and `upheap jira status`. The operator docs:
   the settings, the Secret Manager secret and the Cloud Scheduler job, in configuration.md and operations.md (whose
   "No work between requests" line then names the tick). Shipped alone: the operator sets Jira up and sees it
   checked; nothing is synced. Done when: with a real token, `upheap jira status` names the Jira account after one
   tick; a wrong token shows as refused; two overlapping ticks run the job once. Needs: none.
2. **Link a heap and push title, description and state.** `jira_heap_links`, `jira_issue_links`, `jira_outbox` and
   the helper that marks it from every item use case, the push in the tick, Markdown → ADF, transitions by
   category, `link | unlink | sync`, the heap's `jira_link` and its entry on the heap's page. The user docs get
   `docs/user/jira.md`; product.md and decisions.md get their entries (below). Tests run against a fake Jira served
   in-process. Shipped alone: each item is a child issue with its title, context and status, kept current within
   a minute or two. Done when: linking a heap to a real epic makes the issues once, and a state change moves the
   issue on the next tick. Needs: stage 1.
3. **The rest of the fields, and the audit mark.** Priority (and `--priority-map`), due date, labels, the generated
   section (effort, impact, loose due, steps checklist, link back), and the audit `source` column with its "from
   Jira" label. Shipped alone: every mapped field shows on the issues. Done when: each row of the mapping table,
   except comments, shows on a synced issue. Needs: stage 2.
4. **Comments both ways.** Upheap comments go to Jira with their author; new Jira comments come back through the
   poll; `jira_comment_links` stops echoes. Shipped alone: discussion on either side shows on both. Done when: a
   comment written on each side appears exactly once on the other after two ticks. Needs: stage 2 (3 for the audit mark).
5. **Jira description edits come back.** ADF → Markdown, the hash-based edit check, the conflict rule, and the
   wait for held items. Shipped alone: a description edited in Jira updates the item's context, or lands as a
   comment when both changed. Done when: both cases, and a held item, behave as the Design says. Needs: stage 4.

Each stage updates `docs/user/jira.md` and, where it adds settings, `docs/operator/configuration.md`.

## Decisions

- **An API token the server reads from a deployment secret**, not an Atlassian OAuth app, and not
  a token a person sends for the server to store. Upheap never holds it in its database, so a database dump leaks
  nothing, and there is no encryption key to manage. The cost: one Jira account per server, set by the operator, and
  a redeploy to change it.
- **Poll every minute**, not webhooks. Nothing is needed from Jira's admins.
- **One generic tick**: the server has one outside timer, and scheduled work is a job it runs,
  so the next job needs no new scheduler job, endpoint or token.
- **The epic link is shown to the team**: it is a server row the heap's response carries, shown with
  the heap's links, rather than a heap link someone could edit by hand and break.
- **Agents' comments go to Jira**.
- The outbox is written in the same transaction as the change, rather than calling Jira during the request: a
  request never waits on Jira, a Jira outage never fails an Upheap write, and Cloud Run pauses the CPU once a
  response is sent, so work after the response can't be trusted to finish.
- The tick is an endpoint a scheduler calls, as decision 20 says any timer must be, with an in-process timer only
  as an option for long-lived servers.
- Loose due times go in the description, not the due date, because a Jira due date reads as an exact deadline.
  Blocked maps to the `In Progress` category, because Jira has no blocked category by default.

**product.md** gets a section, "Mirroring to Jira": "1. A person can mirror a heap to a Jira Cloud epic, with the
Jira account the operator set up for them, so others see the work there. 2. Upheap stays where the work is planned: the mirror carries each
item to Jira and keeps it current, and brings back only new comments and edits to the description. 3. What the
mirror writes in Upheap is recorded as coming from Jira." Heaps §5 gets "except a heap mirrored to Jira", and Audit
log §2 gets "A change the Jira mirror brought back says so." "Not a team project tracker" stays.
**decisions.md** gets two entries: "Scheduled work runs from one tick a scheduler calls" (piece 1), with a scheduler
job per task and in-request work as the alternatives; and "The Jira sync runs on the server from an outbox, with one
Jira account from a deployment secret" (piece 2), with a sync run by the CLI on the person's machine, a stored and encrypted
per-person token, and calling Jira during the request as the alternatives. Decision 20's consequences get a pointer to the tick.
architecture.md gets a short section on the tick and the outbox once built.

## Left out

- Importing a Jira space as a heap tree (a separate idea).
- Jira Data Center / Server, more than one Jira account or site per server, and anyone but the owner linking.
- Bringing back from Jira status, fields, or new issues made under the epic.
- Mirroring edits and deletions of comments, questions, documents, and agent runs.
- Story points and sprints.
- Linking from the web app, and mail when a link breaks.

## Later

- Linking in the heap's settings in the web app (with a mockup).
- Mail to the owner when Jira refuses the token or a link pauses.
- A Jira account per person, stored encrypted, if more than one person on a server wants the sync.
- Status changes from Jira back to Upheap, if colleagues start closing issues there.
- Webhooks, if polling every minute turns out too slow or too heavy.
