# Mirroring a heap to Jira

If your server has a Jira Cloud account set up, you can link a heap to a Jira epic. Each item in the heap becomes
a child issue of the epic, so colleagues who live in Jira see the work and its progress, while you keep planning in
Upheap. Two things come back from Jira: new comments, and edits to an issue's description.

Ask the person who runs the server whether it has Jira set up. Without it, the commands below say so.

## Who can link

Only the person the operator named as the Jira owner, and only on a heap they are an admin of. The Jira account is
theirs, so nobody else can make it write in Jira. Every member of the heap can see the link.

## Link a heap

Make the epic in Jira first, then:

```
upheap jira link <heap> <EPIC-KEY>
upheap jira link <heap> <EPIC-KEY> --issue-type Bug
upheap jira link <heap> <EPIC-KEY> --priority-map idea=Lowest,critical=High
```

The server checks that the epic exists and is an epic, then makes an issue for every item that isn't closed, within a
minute or two. New issues are `Task`s unless you give `--issue-type`. A heap links to one epic. Linking it again
replaces the link; the issues already made are kept and reused, never made twice. Linking again also gives every item
that stopped after five failed attempts a fresh start. This is also how to refresh the issues made before a version
that mirrored more fields: linking the heap again pushes every item that isn't closed. A closed item's issue is
left as it is.

Dates written to Jira (the due date, and the date of a loose due time in the description) use the time zone of the
computer that linked the heap, and each link again stores the time zone of the computer that does it.

`upheap heap show <heap>` shows the epic and its address, and the heap's settings page lists it with the heap's other
links.

## What is mirrored

| Upheap | Jira |
| --- | --- |
| Title | Summary (cut to 255 characters) |
| Context | Description, followed by a section Upheap writes (below) |
| Open | A status in the To Do category |
| In progress, blocked | A status in the In Progress category |
| Done, won't do, became another item | A status in the Done category, with the resolution Done or Won't Do |
| Need | Priority: idea is Lowest, nice to have is Low, expected is Medium, critical is Highest |
| An exact deadline | Due date. No due time, or a loose one, leaves it empty |
| Tags | Labels. Spaces in a tag's name become `-` |

`--priority-map` takes `need=Name` pairs, separated by commas, for projects whose priorities are named differently. The
needs are `idea`, `nice_to_have`, `expected` and `critical`; those you leave out keep their names above. The names
aren't checked when you link: a name the project doesn't have shows as Jira's refusal (see below). Linking again
without `--priority-map` goes back to the names above.

Each description ends with a rule and a section headed "Synced from Upheap", which Upheap rewrites whenever the item
changes. It lists, when the item has them:

- Effort and impact.
- A loose due time, such as "around 12 Mar 2027".
- Why the item is blocked, when it has a reason.
- The steps as a checklist, in their order: ☑ for a ticked step, ☐ for an open one, and a struck-through title for a
  dropped one.

Under the list is a link that opens the item in Upheap. It names the team and the heap by their slugs, so changing
either slug pushes every issue of the heap again, closed items' too, to bring its link up to date. A heap with many
issues takes several ticks; changes to items made meanwhile don't wait behind them. Closed items' issues are pushed
while the heap is linked: a slug changed while it is unlinked reaches only the issues of items that aren't closed,
when you link it again.

The status is chosen by its category, so it works with any workflow. An item added or changed later reaches Jira on
the next tick. An item that is closed and has no issue yet isn't made in Jira, whenever it was closed. A Jira issue
is never deleted, and an issue you or a colleague add under the epic is left alone.

Labels are set to match the item's tags exactly: a label a colleague adds in Jira is removed the next time the item
is pushed. Renaming a tag, the heap's or the team's, relabels the issues of every item that carries it on the next
push. A project whose screen lacks the priority, due date or labels field, or has no priority of that name, still
gets the item with its other fields; the link's last error says which field Jira wouldn't take and why, as
`<issue>: Jira won't take priority: <Jira's message>`, and the next push of the item tries again.

### Comments

Comments go both ways.

- Every comment on an item, agents' too, is added to its issue with its author: "From Upheap, Ada", or "From Upheap,
  Ada's agent" for one an agent wrote. Comments written before the heap was linked go too, the first time the item is
  pushed; an item that was already synced before comments were mirrored sends its old comments the next time it
  changes.
- A new comment on the issue comes back, by the next tick or two (a minute or two when the tick runs every minute), as a
  comment on the item written as the person who linked the heap, and starting "From Jira, <author> (<issue>):". Its
  history entry says it came from Jira. A comment on another person's item that their agent is working on waits until
  the agent's turn ends.
- A comment is never sent back to where it came from.
- Editing or deleting a comment isn't mirrored on either side. A comment an item can't take (an item holds at most 200)
  is skipped, and noted briefly in the link's last error. Comments on issues that Upheap didn't make are ignored.
  While the heap is archived, Jira comments wait, and come back once it is unarchived.

### Descriptions

A description edited in Jira comes back, by the next tick or two. Upheap looks at the description without the section
it writes (above), and acts only on an edit made since it last wrote the description.

- If the item's context didn't change in Upheap since then, the Jira text becomes the context, written as the person
  who linked the heap. Its history entry says it came from Jira. The description in Jira is then written again, with
  the section, from the new context.
- If the context changed in Upheap too, Upheap keeps its context. The Jira text goes on the item as a comment starting
  "**Jira description edited** (<issue>), not applied because the context changed here too:", and the description in
  Jira is overwritten with Upheap's. The same happens to text that can't be a context, such as one longer than 20,000
  characters, with the reason in place of "the context changed here too".
- While an agent is working on the item, another person's or your own, a Jira edit that would become the context
  waits until the agent's turn ends; the rest of the item is still pushed, but its description isn't, so the edit
  isn't overwritten meanwhile. A Jira edit that would go on the item as a comment waits only for another person's
  agent, since you may comment on your own item while your agent works on it.
- If the comment can't be written (the item already has 200 comments), the link's last error says so, and the
  description in Jira is still overwritten.
- Jira can't refuse a write made over a newer edit, so an edit made in Jira in the second or so between Upheap
  reading the description and writing it is overwritten without being seen.

Issues made before this version are watched for description edits only after Upheap next writes their description,
which happens when the item's context or its section changes. Who edited in Jira isn't recorded.

Anything else edited in Jira doesn't come back, and is overwritten only for what changed in Upheap: the summary when
the title differs, the description when the context or anything in the section changed, the priority, due date and
labels when they differ, and the status when its category differs from the item's state.

### Moving an item

Moving an item to a heap that isn't linked adds one last comment to its issue, "Moved out of the synced heap in
Upheap", and the issue stops syncing. Moving it to another linked heap moves the issue under that heap's epic. Moving
it back into a linked heap syncs the same issue again.

## Push now, and stop

```
upheap jira sync <heap>
upheap jira unlink <heap>
```

`sync` runs the server's whole Jira job now, not just this heap, which includes copying new Jira comments, and prints
how many items it pushed, how many failed and how many are left for the next tick. It is useful after a first link.
It says the job is busy if a tick is already running it.

`unlink` stops the mirror. The issues stay in Jira as they are. Linking the heap again, to the same epic or another,
picks them up: the issues of items that aren't closed are pushed again, and move under the epic it is linked to. The
issues of closed items keep the link and the epic they had before the unlink.

## When something is wrong

`upheap jira status` shows whether Jira accepts the server's account. `upheap heap show` prints the link's
`last error` under the epic when the last pass had a failure, as `<issue or item>: <message>`. The server tries an
item five times and then leaves it until it changes again.

| What you see | Meaning |
| --- | --- |
| The Jira account is refused | The token is wrong or revoked. The operator replaces it |
| The owner lost access to the heap | The owner left the team or isn't an admin of the heap any more; an admin must be again, or unlink |
| The epic is not found, or not an epic | Check the key; a Jira admin may have deleted or retyped it |
| An issue type error on creating | The project has no issue type with that name; link again with `--issue-type` |
| Jira is busy or down | The pass stops, shows the error on the heap, and the items are tried again on the next tick. A busy Jira, a network failure or a timeout counts no failed attempt; a server error (`5xx`) in answer to a write does, so an item Jira can't write doesn't hold up the others for ever |
