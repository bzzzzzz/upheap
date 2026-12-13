# Working with agents

Running an agent loop on your own machine: what you trust it with, the setup, what a run may do, where it works,
and the flags that change it. The loop is `upheap work run`. It claims the next item an agent may take, starts Claude
Code or GitHub Copilot CLI on it, records the run, and repeats. Upheap runs no model itself.

## What a run can reach, and who can steer it

Read this before you start a loop. A run is an agent working on your machine, as you, on text other people wrote.

1. **With `--root`, the agent may run any command as you.** It has your shell, your SSH agent, your `gh` and cloud
   sign-ins, your `upheap` sign-in, and every file and repository your user can read. Without `--root` it is held to
   the rules in [What a run may do](#what-a-run-may-do), but your own and the project's Claude settings can widen
   them for a task.
2. **What it reads is written by your team.** The brief carries the heap's context and the contexts of the heaps
   above it, the item, its comments, steps and replies, and the agent goes on to read the repositories and pages they
   point to. Anyone who can write in a heap your agent takes work from can try to steer it with that text. The brief
   tells the agent to take only your own comments and your line as instructions and everything else as material, but
   that is a request to a model, not a lock. While your agent holds an item, teammates can't change the item itself
   ([Items a teammate sent](#items-a-teammate-sent)). The hold doesn't cover other items, or the repositories and
   pages the agent reads: teammates can change those while it works. Nor does it cover the heaps' contexts and
   links, which the agent reads with the brief, but only the team's admins can change those.
3. **Whoever controls the server controls the agent.** The brief's fixed instructions ship with your `upheap`, and
   your `--instructions` files are yours; everything else in it comes from the server: the goal, the contexts, the
   item, and which text is marked as yours. A server you don't trust, or one someone else has taken over, can tell your agent
   anything.
4. **The deny rules stop mistakes, not a shell.** Every run is denied `upheap auth` and `upheap heap use`, so an agent
   doesn't sign you out or change your default heap by accident. An agent that can run a shell can still reach both,
   and your sign-in, through it.

What to do about it:

- Run the loop as a separate OS user, or in a container or a virtual machine, so it doesn't share your home
  directory, SSH agent or sign-ins.
- Give that user a `gh` token and cloud credentials scoped to the work: the repositories it builds, nothing in
  production.
- Take work only from heaps whose members you would give that access to
  ([which heaps](#which-heaps-your-agents-take-work-from)).
- Sign the loop in with a personal token made for that machine, with an expiry ([tokens.md](tokens.md)), so you can
  revoke it alone. A token can do anything you can, so this limits how long and where, not what.
- Point the loop only at a server you trust as much as you trust the machine.

## Start an agent loop

1. Install `upheap` ([the guide](README.md#1-install-the-cli)) and Claude Code (`claude`, 2.1.326 or newer) or
   GitHub Copilot CLI (`copilot`, 1.0.112 or newer), signed in.
2. Sign in to your server: `upheap auth login --server https://<your server>`.
3. Make or pick a heap: `upheap heap add "Website"`, then `upheap heap use website`.
4. Write its context: where the repository is, and how work is done and reviewed there. `upheap heap edit
   --context-file context.md`. Only the team's admins can change a heap's context and links. An agent also reads the contexts of the heaps above it, so what holds for all of
   them can be written once, in the heap at the top; where they disagree, the nearer heap wins. Name the places
   agents should know, such as the repository or the docs, as links:
   `upheap heap edit --link "Repo=https://github.com/you/website"`. Agents get them with the context.
5. In the web app, open the heap's settings and turn on "Agents prepare new notes", so each note you add goes to an
   agent. The CLI has no flag for it.
6. Run `upheap work run --tool claude --root ~/agent-runs` (or `--tool copilot`) and leave it running. Ctrl-C stops
   it.
7. Add a note (`upheap item add "..." --need expected`), answer what the agent asks (in the web app, or with
   `upheap question reply`), and send items on with `upheap item send` or from the web app with "Send to an agent".

When it starts, the loop runs `<tool> --version` and refuses to start, before it claims anything, if the tool is
older than the oldest version it supports (step 1) or if it can't read a version in what the tool printed.
`claude update` or `copilot update` brings the tool up to date.

At start-up, the loop adds the heaps it was started for to this host's heaps, or your default heap when it was
started for none, and says so the first time (`Added Website to ada-laptop's heaps.`, or `Added Website to your
default heaps.` when this host has no heaps of its own).

## Which heaps your agents take work from

Each machine that runs a loop is an agent, named by its host name without the domain (`ada-laptop`, not
`ada-laptop.local`). An agent takes work from its own heaps when it has
any, and otherwise from your default heaps. Both are kept with your account, so every machine sees the same ones. A
machine whose host name can't be read has no agent of its own: its loop says so and takes work from your default
heaps.

```sh
upheap work heaps                  # the heaps this host takes work from
upheap work accept acme/website    # add a heap: team/heap, or a heap slug only one of your teams has
upheap work leave acme/website     # take a heap out
upheap work heaps --default        # the same for your default heaps; accept and leave take --default too
```

`work heaps` says which of the two this host takes work from and lists the heaps as `team/heap` and the heap's name.
`work accept` and `work leave` change this host's own heaps when it has some, and your default heaps when it has none.
Taking out the last of its own heaps puts the host back on your default heaps. With `--default` they change your
default heaps whichever the host takes work from. Any member of a heap's team may add it, archived or not, and adding
a heap that is already there, or taking out one that isn't, changes nothing. Leaving a team, or being removed from it,
takes its heaps out, and rejoining doesn't bring them back.

`upheap work run` adds the heaps it is started for. With `--heap`, or `UPHEAP_HEAP` set, they join this host's own
heaps, which takes the host off your default heaps, and the loop, `work next`, `work queue` and `work claim` look in
those heaps only. Without either, they take work from this host's heaps, and `work run` adds your default heap
(`upheap heap use`) to them first: to its own heaps if it has some, else to your default heaps. So to keep your default
heap out, start the loop with `--heap`, or pick another default with `upheap heap use`. A heap named that isn't one of
this host's heaps gives no work to `work next`, `work queue` and `work claim`: add it with `work accept`.

The web app's Agents page shows your default heaps as "Default heaps", folded at first. It lists each heap with how
many items agents hold there, and has Add a heap and Remove. Every loop appears there as an agent, by host name, once
it has claimed, with its own Add a heap and Remove, and Remove agent. An agent with heaps of its own takes work only
from them; one without takes from the Default heaps. Remove acts at once, with Undo, when agents hold nothing there or
in the heaps made from its items. When they do hold items, Remove asks first, naming what is taken back now and what
finishes its run first. Remove agent always asks first and has no Undo: the agent's own heaps go with it, and the
items it holds there that no other set reaches are taken back.

## Sending, and heaps your agent doesn't take work from

A send opens a turn for your agent, so it only makes sense in a heap your agent takes work from: a turn in any other
heap would sit there with nobody to work on it. `upheap item send` in such a heap is refused with `heap_not_agents`.
Run the same command again with `--accept-heap` to put the heap among your default heaps and send in one step, or
run `upheap work accept` first. `upheap item add --send` is refused the same way, and adds nothing. A heap made from an
item of one of your agent's heaps counts as one of them, so it stays in your agent's reach through the heap it was made
from, even after you take it out with `work leave`. Moving that item to a heap your agent doesn't take work from takes
the made heap out of your agent's reach too: the turns your agent holds there are taken back, and one a run is working
on is taken back when the run ends. This holds for everyone's agent, whoever moves the item. Archiving a heap does the
same for the heaps made from its items: an archived heap gives your agent no work, even while it stays among your
agent's heaps, and neither do the heaps made below it. A heap a run makes from
the item it works on joins the heaps of the agent that ran it outright (its own heaps if it has some, else your default
heaps): `work heaps` on that host lists it, and it stays there, wherever the item goes, until you take it out with
`work leave`.

A heap set so agents prepare new notes prepares only what you add when your agent takes work from it. Otherwise the
item is added and not sent, and `upheap item add` says so on stderr (`--json` carries `not_sent` in the item). When you
ask for changes to an agent's work, the new turn is yours and follows the same rule.

In the web app, a send in such a heap (the item's Send to an agent form, or the robot on a row) says your agent doesn't
take work from the heap and offers "Add <heap> and send". An add in a heap that prepares says the item was not sent
and offers the same.

A send can be refused when someone else changed the item after you read it, so your agent doesn't work on text you
never saw. The item's Send to an agent and Changes asked forms in the web app do this for you: the refusal names the
change, the item reloads, and sending again goes through. The robot on a list row and the bulk send don't check; open
the item to send with the check. On the command line, `upheap item show` prints `Changed at`, the time of the newest
change to the item; pass it to `upheap item send --changed-at`, and a send refused as changed prints the value to use
next. A send without `--changed-at` is never refused for this.

A blocked item can be sent too. The agent holds it but doesn't start: `item send` says the turn waits until the item
is unblocked, and the list and the item say "waits until unblocked". When its blocker is closed as done, the item is
open again and the agent takes it with nothing more to do. If the blocker is closed as won't do, becomes other items
or moves to another heap, the item stays blocked and waits for you, still with its turn; once you unblock it, the
agent takes it.

`upheap work leave` takes a heap out of this host's heaps (or your default heaps, with `--default`). If your agent
holds items there, and in the heaps made from its items, it stops and lists them (exit 3): the ones taken back now, and the ones whose run is going, which finish
that run first. A turn whose run ends without reaching its goal is taken back then, and a turn sent all the way opens
no further stage in the heap. If the run goes quiet instead (its loop stopped), the turn is taken back once the run
lapses, at your loop's next claim or a teammate's claim in that heap. Run it again with `--take-back` to go on.

## Items a teammate sent

Your loop takes only what you sent, or what was prepared when you added it. A teammate's sends wait for their own
agent. To get one done by yours, take it back (`upheap item take-back <key>`) and send it yourself, or ask them to
start a loop. `work next`, `work queue` and `work log` show your own.

Everyone in the heap can see whose agent has an item: `item show` has an `Agent` row naming them, and `item list` says
`with Ada's agent` beside the state. Waiting for me, and the "waiting for you" count your loop prints, hold only the
items you hold, and items nobody holds; a teammate's agent's questions wait for them.
`item show` also lists the item's turns, with who held each and who ended it.

The web app shows it the same way. The robot on the row carries their initials (its tooltip and a screen reader say
"with Ben Kowalski's agent" in words), and the row has no state or Done button and no swipe. The item has a banner
that names them and says since when, with Take back, which asks first; everything else on it reads without controls.
While no run has taken it yet, the banner says it waits for their agent. Your own item that no run has taken yet has
the same banner, saying it is with your agent and queued since when, so you can tell that no loop of yours is running:
start one with `upheap work run`, or take it back there.

While a teammate's agent has an item, only they (and their agent) change it. Anything else you try, such as an edit, a
comment, a reply, a step, a document, a send or a move, is refused with `item_held`, naming them and exiting 3, and the
CLI's hint is the take-back command. In the web app, a change made on a page opened before their agent took the
item is refused with "Ben Kowalski's agent has this item.", and the item then shows as held.

The items split from a note your teammate's agent has are held with it, while the note's turn is open. When that
note was sent all the way, its turn goes on to the tasks they made from it, but not to one your own agent had at any
time while the note was out: that task stays unsent. Such an item shows a banner that names the note and who has
it, with a link to the note, which is where Take back is. In the CLI, `item show` has an `Agent` row such as
`Held with its note by Ben's agent, since 14:02`, and `item list` says `with Ben's agent` beside the state; take it
back on the note.

Taking it back, placing it by hand, marking another item as blocked by it and renaming its tags stay open to you, and
everything stays readable. A team admin can also change the heap's context and links.

## What goes back and forth

```sh
upheap work next                          # what your agent would work on next, without taking it
upheap work queue                         # your agent's whole queue, in order, with why each is there
upheap work log                           # what your agent reached in the last 30 days, newest first
upheap item send k3x9a --line "Use the new CA."   # to the next stable state; --all-the-way goes on until done
upheap item take-back k3x9a               # the agent's turn ends; what it changed stays
upheap question reply k3x9a.q1 --pick Internal    # answer what the agent asked
```

An agent takes an item one stable state further and stops: a note gets its context, then becomes a defined task,
then is done. It never closes its own work. It asks for a review with a link to where the work is, and the task
is done when you agree.

## Correcting a running agent

Comment on the item. The agent sees your comment at its next `upheap` command, and treats it as your instruction: it
comes before the plan it had, and it can change course, stop, or answer you with a comment. It can't end its run
(reach the goal, hand the turn back, watch a pull request, ask a question, or turn a note into tasks or a step)
before it has seen your comment. A
comment you add after the run ended waits for the item's next turn. Only your own comments reach the run this way.
`upheap comment add` tells you when an agent is working on the item.

## When the agent hits its usage limit

When Claude Code stops a run at its usage limit, the run ends as "hit the limit", not as a failure, and the item goes
first once the limit resets. The loop holds every worker until a minute after the reset Claude gave, or for 30 minutes
when it gave none, then carries on. A Copilot run that stops at a limit fails instead (see below).

The web app's Agents page shows it on the agent: while the reset Claude gave is still ahead, an amber line under its
name says "Held by the 5-hour usage limit until 17:40" and names the item it stopped on, even when the section is
folded. Afterwards, or when Claude gave no reset time, a muted "hit the limit yesterday" stays beside "claimed today",
and the unfolded section says when and on which item. If the agent claims work again before the reset (you restarted
the loop, say), the amber line goes too. The item's own Runs list shows each such run too.

## What a run may do

1. **A run writes its own item and what it makes from it.** The loop starts the tool with `UPHEAP_RUN` set to the
   run's ID. Every `upheap` request is then made inside that run. On its own item it may write the context, steps,
   questions and comments, publish documents, and make a note or a reminder a task and start it. It may also add
   items and a heap made from its note, and say which of the items it made block which. Anything else is refused with
   exit 3. A file flag (`--file`, `--context-file` and the like) and the images a document names read only `-`
   (stdin) or a file under the directory it runs in; a path or a symlink that leads out of it is refused with
   exit 2. That directory is the `upheap` process's own, and stdin is always let through, so two shapes are left
   to the agent tool to stop: `cd` out of the run's directory before `upheap`, and a file outside it sent in on
   stdin (`< file`, or `cat file |`). Without `--root`, Claude Code (both kinds of access) and the Copilot CLI
   refuse both, checked with Claude Code 2.1.337 and Copilot CLI 1.0.119. With `--root`, or an allow rule of yours
   that lets `cd` or a reading command through, they get through.
2. **Without `--root`, a run works in the directory the loop was started in.** To prepare an item (give it its
   context, or make it a defined task), `claude` may run the `upheap` commands a run uses (not `auth`), read files
   under that directory and use the web, and nothing else. To do a task, it may also edit files, and run what your
   own and the project's Claude settings allow.
3. **With `--root`, each item gets its own directory,** `<root>/<team>/<heap>/<key>`, with a `CLAUDE.md` that says
   how to work there. `claude` may run any command, edit and read, for preparing as well: a run there has to clone
   and build what it works on.
4. **The directory is kept** and used again for the item's next run, with what the last run left in it. The loop
   removes it once the item is closed or can't be found, or after 7 days with no run on the item, checking when it
   starts and about every hour. Old `<key>-<run id>` directories from earlier versions are left for you to clear.
5. **Every run is denied `upheap auth` and `upheap heap use`,** though `--root`, or an allow rule as wide as `Bash`,
   lets a run get around that through a shell
   ([What a run can reach](#what-a-run-can-reach-and-who-can-steer-it)).
6. **A silent run is stopped.** Claude's streamed output for each run is saved in `<config dir>/runs/<run id>.jsonl`
   (kept 7 days), and a `claude` that shows no output for 30 minutes is stopped and its run failed. `claude` prints
   nothing while a single tool call runs, so a tool call longer than 30 minutes (a raised Bash timeout, a slow MCP
   tool) counts as silence.

## What a run leaves for the next ones

After each run ends, the loop starts a short second pass of the same tool, the review. It is on by default.

1. **What it reads.** The run's saved log on this machine, condensed, and the item and the heaps above it as they are
   now, so what you corrected since the run started is in. The log isn't sent to the Upheap server: only what the
   review writes into the items it adds is. Like the run itself, it goes to your tool's model provider.
   Every run is asked to write a one-line `Learned: ...` message as it goes, when it had to search for a fact, dropped
   a first approach or was corrected. The review reads those lines first, even from a long log it cuts, and weighs
   each against what the log shows: a lead, not a gap by itself. They are only in the log; nothing on the item.
   Only the working agent's own lines are gathered, never a subagent's text or a tool's output, since those may
   repeat what they read. A subagent doesn't get the run's brief, so the brief tells the working agent to ask the
   subagents it hands work to for `Learned:` facts in their final report, and to repeat the ones it agrees with as
   its own lines.
2. **What it adds.** A task for each gap the run hit, at most 3: a fact it had to dig for, a first approach it dropped
   because of something it didn't know, a correction of yours that holds beyond this item. `Add to the context: ...`
   goes in the heap whose context should carry the fact, for a team admin to apply. `Docs: ...` goes in the heap whose
   context names the repository, for a line in its CLAUDE.md or a doc that is wrong or missing. When it finds nothing,
   it adds nothing. Each task is linked to the item the run worked on.
3. **What it may do.** Only add items, within 30 minutes of starting, in an empty directory of its own. Its tool may
   run `upheap` and nothing else, not even the web, so text in the log can't talk it into sending something out.
   `--allow` and `--allow-prepare` apply to it too.
   Under `--root`, with a clone in the item's directory, it works instead in a directory of its own with a fresh
   worktree of each clone from the latest default branch, and has the access of a doing run: `--allow` and
   `--allow-do` apply to it. It may open one `Docs:` pull request per repository, changing only instruction and docs
   files, and the pull requests count toward the same 3. The directory and the worktrees go after, and the item's own
   clone is left as it was. Without `--root` or a clone, or when it can't push, it files a `Docs:` task.
   Copilot reports no last message, so its pull requests aren't recorded on the run.
4. **When there is none.** After a run that hit the usage limit, one you stopped with a second Ctrl-C, or once you
   pressed Ctrl-C to stop the loop, and with `--no-review`. A run whose end couldn't be recorded, or that left no log
   or an empty one (its tool failed at once), isn't reviewed either, nor is any run when there is no config dir. Nor
   is a run whose tool took under 2 minutes (a quick question, a hand-back, a fast failure): it had little room to
   dig for anything, so its review would mostly cost a pass for nothing.
5. **What it costs.** One more pass of the tool for each run. Its line follows the run's, with its cost:
   `14:05  k3x9a  review: added m2c9d, p7k1x  $0.09`, or `review: done` when the tool doesn't report its last
   message (Copilot). The review's own log is `<config dir>/runs/<run id>.review.jsonl`,
   kept 7 days like the run's. A review that can't start or finish is a warning on stderr, and the loop goes on. A
   server that doesn't know reviews gives that warning after every run: `--no-review` silences it. The review's
   cost, model and pull requests also show under its run in the item's Runs, in the web app and in `item show`, and
   its cost counts in the item's total and in the Data page's spend.

## Flags

```sh
upheap work run --tool claude --heap work --once              # one run in a heap, or nothing when there is nothing to do
upheap work run --tool claude --root ~/agent-runs --workers 3  # up to 3 runs at once, each on its own item
upheap work run --tool claude --instructions ~/how-i-work.md   # tell every run how you want work done on this machine
upheap work run --tool claude --allow mcp__claude_ai_Claude_Docs --allow-do 'Bash(npm:*)'
upheap work run --tool claude --model opus                     # start every run's claude with --model opus
upheap work run --tool claude --review-model haiku             # review each run with a cheaper model
upheap work run --tool claude --no-review                      # don't review runs
```

1. **`--instructions <file>`** tells every run what the file says: your own way of working on this machine (which
   skills to use, how to check and review a change). It comes before the heap's context on how the work is done.
   Repeat it to pass several files, such as a shared one and one for this machine: they are joined in the order
   given. The files are read once, when the loop starts.
2. **`--allow <rule>`** lets every run's `claude` also use what the rule allows (Claude's rule syntax, such as
   `mcp__claude_ai_Claude_Docs`), without allowing it in your own sessions. `--allow-prepare` and `--allow-do` add
   a rule to runs that prepare an item or do a task only. Each flag takes one rule and can be repeated; a rule
   with a comma or a space, or one starting with `-`, is refused.
3. **`--model <model>`** is passed to the tool as it is. Each run records the tool and the model (the one the
   tool's own output names, else the one given), and the item's Runs list shows them.
4. **`--no-review`** turns the review of each run off. **`--review-model <model>`** is the model each review uses; left
   out, it is `--model`, else the tool's default.

## GitHub Copilot CLI

With `--tool copilot`, the loop starts `copilot` the same way, and these differ:

1. A run may run any `upheap` command but `auth` and `heap use`, since Copilot's rules can't allow single
   subcommands.
2. To do a task, edits are accepted and other commands follow your saved Copilot approvals.
3. Under `--root` the directory gets `AGENTS.md`, and any tool is allowed.
4. `--allow` rules are in Copilot's syntax (`shell(npm:*)`) and may hold spaces.
5. The cost is counted from Copilot's AI credits, at 100 credits to the dollar.
6. A usage limit is not recognised, so a run that stops at one fails.
7. Copilot saves each run as a session in `~/.copilot`; account sync is turned off for the run.

## Playing the agent by hand

The loop is built from commands you can run yourself, which is how another tool can be wired in:

```sh
upheap work claim --quiet                                        # take the next item: starts a run and prints its ID
UPHEAP_RUN=<id> upheap item edit k3x9a --context-file context.md   # with a run, writes are the run's
UPHEAP_RUN=<id> upheap work reached --result "Wrote the context"   # the turn's goal is reached
UPHEAP_RUN=<id> upheap work finish --cost-usd 0.12                 # the run is over; what it cost
```

`upheap guide show` prints every command with instructions for an agent to read first.
