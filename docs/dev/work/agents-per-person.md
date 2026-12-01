# Agents per person: design

An item sent to an agent goes to the agent of the person who sent it, and nobody else changes it while that agent
has it. Design in progress. Agreed so far: sections 1 to 3.

## Constraints

1. An agent acts as the person: it uses their own sign-in and has no account of its own
   ([decisions.md](../decisions.md), decision 50).
2. The loop runs on the person's own machine, as `upheap work run` driving an agent tool they already have. Upheap
   hosts no workers.
3. A shared heap stays shared: every member of the team sees every item in it, and can add and edit items. While an
   agent has an item, though, the item may be closed to everyone but the person whose agent it is: no edits,
   replies to its questions or comments from the others.
4. A loop started the way it is started today keeps working after an upgrade, without the person changing
   anything.
5. Everything [product.md](../product.md) commits to outside "Working with agents", "The agent loop" and the roles
   table stays as it is: one ranking per heap, no assignees, nothing deleted, every action in the audit log.

## 1. Value

**Who it's for and the problem.** People who share a heap in a team, where more than one of them runs an agent
loop. Today a loop takes every item an agent may pick up in the heaps it was pointed at, whoever sent it. So what
one person sends may be done by a teammate's loop, on the teammate's machine, with the teammate's access, at
their cost. And a person's own loop does what teammates sent, and keeps reading what teammates write on the item
while it works: a teammate's edit or reply steers an agent that runs with someone else's access.

Against the pitch ("part of that work can be handed to AI agents"): handing an item to an agent means handing it to
my agent.

**What it gives the person:**

- Send an item to an agent and know it is my agent that does it: on my machine, with my access, at my cost.
- Say once which heaps my agent takes work from.
- Know that my agent acts on the item as I sent it and on what I wrote since, not on what someone else added
  while it worked.
- In a shared heap, see whose agent has an item.

**What it is not:**

- **Not assignees.** An item still has no owner. It is with one person's agent for a turn, and everyone's again
  when the turn ends.
- **Not accounts for agents.** An agent is still the person, working in a run.
- **Not a team's pool of workers.** There is no agent that takes what anyone sends. Each person who wants work done
  by an agent runs one.
- **Not a sandbox.** It decides whose words an agent acts on. What an agent may do on the machine is the loop's
  and the tool's business, as it is today.

## 2. Golden path

Ada and Ben are members of a team with a shared heap, Website. Both run a loop.

1. Ada starts her loop, signed in as herself. It is her agent: it takes only what she sent.
2. Ada picks the heaps her agent takes work from: Website and her Personal heap. She gets back one queue across
   them, hers alone, ordered by the heaps' rankings and her own priorities for the heaps.
3. In Website, Ada opens a note Ben wrote, reads it, and sends it to an agent. The item is with Ada's agent, and
   the list shows that to everyone in the team.
4. Ada's loop takes the item when it is next in her queue. Ben's loop, which also works in Website, never takes it.
5. While Ada's agent has the item, Ben sees it and what the agent writes on it, and can't change it: no edit, no
   comment, no reply to its questions. Ada can do all three.
6. The agent asks a question. It waits for Ada, in her Waiting for me, and for nobody else. She answers, and the
   agent carries on.
7. The agent reaches the next stable state, or asks Ada for a review and she approves. The turn ends, and the item
   is everyone's again: Ben can edit it and comment.
8. Ben adds a line to the item and sends it on. Now it is with Ben's agent, and Ada is the one who can't change it.

### Commitments

Core ones are marked. They are the promises a product change alone could break.

**Whose agent**

1. **(core)** An item sent to an agent goes to the agent of the person who sent it, whoever wrote or edited the
   item before. No other person's loop ever takes it.
2. A person has one agent, however many loops they run and on however many machines. All of them take from the
   same queue.
3. Everyone who can see an item sees whether an agent has it and whose.
4. A heap set so agents prepare what's added sends each new item to the agent of the person who added it. When
   that person's agent doesn't take work from the heap, the item is not sent.

**Which heaps**

5. **(core)** A person says which heaps their agent takes work from, and it takes work from no other. A heap their
   agent makes out of an item in one of those heaps is included, as today.
6. The choice belongs to the person, not to one loop, so sending knows it: a person who sends an item in a heap
   their agent doesn't take work from is told so when they send.
7. A loop started as it is today keeps running with no change by the person, in the heaps it was started for. What
   changes for it is commitment 1: it no longer takes what teammates sent.

**While an agent has an item**

8. **(core)** From the send until the turn ends, only the person whose agent has the item, and that agent, change
   the item: its context, steps, fields and state, its comments, and the replies to its questions. Everyone else in
   the team can read all of it. The promise covers the item and no more: the heap's context, which every run also
   reads, stays open to every member's edits as it is today. It guards against a teammate getting in the way of
   an agent's work, not against one who sets out to steer it.
9. **(core)** Any member who may send an item may take it back from anyone's agent. That ends the turn and opens
   the item to everyone; what the agent changed stays. Taking back stops an agent and never tells it anything.
10. What an agent asks, and the reviews it asks for, wait for the person whose agent it is, and for nobody else.
11. Sending is the person's word for the item as it stands: what teammates wrote before the send is what the
    sender read and passed on.

### Actors

| Actor | What they may do |
| --- | --- |
| The sender | Everything a member may today. While their agent has an item: edit it, comment, answer its questions, review, take it back. |
| A teammate | Everything a member may today on items no agent has, and on items their own agent has. On an item another person's agent has: read it, and take it back. |
| An agent | What its person may, within its run and on its own item and what it makes from it, as today. |
| A team admin | As a teammate, and sets whether a heap's agents prepare what's added, as today. |

### Out

- Sending an item to a teammate's agent.
- An agent shared by a team, or one that takes what anyone sends.
- More than one agent per person, each with its own heaps.
- Handing an item from one person's agent to another's in the middle of a turn. Taking it back and sending it
  again does that.

## 3. Workflows

Each flow is marked **loop** (done many times a week), **setup** (once or rarely) or **recovery** (after a mistake
or a failure).

### The sender

**S1. Start my agent** (setup, once per machine)

1. Sign in on the machine.
2. Say which heaps my agent takes work from.
3. Start the loop and leave it running.

**S2. Change the heaps my agent takes work from** (setup, now and then)

1. Look at the heaps my agent takes work from.
2. Add one or take one out.
3. See what my agent still has in a heap I took out.

**S3. Send an item** (loop, several times a day)

1. Open an item in a heap, mine or shared, written by anyone, and read it.
2. Send it: one stable state further, straight to a defined task, or all the way.
3. See that it is with my agent, and whether a run has it or it waits in my queue.

**S4. Add a note where agents prepare what's added** (loop, several times a day)

1. Add a note to the heap.
2. See that it went to my agent.

**S5. Answer my agent** (loop, several times a day)

1. Open what waits for me: the questions and reviews of my agent, with those of items no agent has.
2. Reply. The agent carries on.

**S6. Add to an item my agent has** (loop, a few times a week)

1. Open the item and edit it or comment.
2. The agent reads it at its next run.

**S7. Look at my agent's work** (loop, about once a day)

1. See my queue: what my agent takes next, across my heaps, and why.
2. See what my agent reached lately.

**S8. Sent where my agent doesn't work** (recovery)

1. Send an item, or add a note to a heap that prepares, in a heap my agent doesn't take work from.
2. Be told so at that moment, and offered to add the heap to my agent's.
3. Say yes, and the item is sent; or say no, and it stays unsent.

**S9. My loop isn't running** (recovery)

1. See, on any item I sent, that it waits for my agent and no run has it.
2. Start the loop, or take the item back.

**S10. Stop my agent on an item** (recovery)

1. Take the item back. The run stops, and the item is open to everyone.

**S11. A teammate took my item back** (recovery)

1. See on the item that the turn ended, who took it back and when.
2. Send it again, or leave it.

### A teammate

**T1. Meet an item another person's agent has** (loop, several times a day)

1. See in the list that an agent has the item, and whose.
2. Open it and read everything, the agent's progress included.
3. See that it can't be changed now, and why.

**T2. Send an item on after someone else's turn** (loop, a few times a week)

1. Open an item whose turn has ended.
2. Edit it or comment, and send it. It is with my agent now.

**T3. Something to add to an item another person's agent has** (recovery)

1. Wait for the turn to end and add it then, or
2. take the item back, add it, and send it to my own agent or leave it.

**T4. The item's sender is away** (recovery)

1. See that the item has waited for its sender or their agent, and since when.
2. Take it back. It is open to everyone.

**T5. After the upgrade, my sends are no longer done by a teammate's loop** (recovery, once)

1. See that the items I sent wait for my agent, which isn't running.
2. Start a loop of my own, or take the items back.

### A team admin

**A1. Set a heap so agents prepare what's added** (setup, rarely)

1. Turn the setting on, as today.
2. Read there that each note goes to the agent of whoever adds it.

### User stories

| # | Who | Does | Gets | From |
| --- | --- | --- | --- | --- |
| 1 | A person | Says which heaps their agent takes work from | A list they can read and change, kept with their account | S1, S2 |
| 2 | A person | Starts a loop | An agent that takes only what they sent, in those heaps | S1 |
| 3 | A person | Takes a heap out | What their agent still has there, shown | S2 |
| 4 | A person | Sends an item anyone wrote | The item with their own agent, and its place: in a run, or waiting | S3 |
| 5 | A person | Adds a note to a heap that prepares | The note with their own agent | S4 |
| 6 | A person | Opens what waits for them | Their own agent's questions and reviews, and never another agent's | S5 |
| 7 | A person | Edits or comments on an item their agent has | The change saved, and read by the next run | S6 |
| 8 | A person | Looks at the agents' queue and results | Their own agent's, across their heaps | S7 |
| 9 | A person | Sends in a heap their agent doesn't take work from | A plain statement of that, and the way to add the heap | S8 |
| 10 | A person | Looks at an item they sent while no loop runs | That it waits for their agent, and since when | S9, T5 |
| 11 | Anyone in the team | Looks at the list | Which items an agent has, and whose | T1 |
| 12 | A teammate | Opens an item another person's agent has | All of it to read, and why it can't be changed | T1 |
| 13 | A teammate | Tries to change that item through any client | A refusal that names whose agent has it | T1, T3 |
| 14 | Anyone in the team | Takes an item back from anyone's agent | The run stopped, the turn ended, the item open to all | S10, T3, T4 |
| 15 | A person | Opens an item taken back from their agent | Who took it back and when | S11 |
| 16 | An admin | Opens the prepare setting | That notes go to each adder's own agent | A1 |

### Not core

- Telling the sender something about an item their agent has, from inside Upheap. A teammate waits or takes it back.
- Telling a person that a teammate took their item back, other than on the item.
- Looking at a teammate's queue, or at what their agent reached, as a list. Each item still shows its own runs.
- Moving every item one agent has to another person's in one go.

## 4. Behaviours

### Concepts

- **A turn** is what it is today: an item handed to an agent, for one stable state or all the way. It gains a
  **holder**: the person whose word opened it. The holder is set when the turn opens and never changes. A turn is
  open or ended, as today.
- **A person's agent** is every run made under that person's sign-in. It has no record or state of its own.
- **A person's agent heaps** are the heaps their agent takes work from: a set that belongs to the person, of heaps
  they may edit items in. A heap is in the set or not.
- **A person's queue** is the open turns they hold that an agent may pick up now, in the order the queue has
  today.
- **A held item** is an item with an open turn. It is held by the turn's holder. Nothing is stored for it: an item
  is held exactly while its turn is open.

### Rules

**Who holds a turn**

1. A turn opened by a send is held by the person who sent. A turn opened because the heap prepares what's added is
   held by the person who added the item, or the person whose run added it.
2. The next turn of a send that goes all the way opens in the transaction that ends the one before, as today, and
   has the same holder. The item is never unheld between the stages of one send.
3. Changes asked on a turn that has ended open a new turn held by the person who asked for them.
4. A run can be started only on a turn its person holds. No other person's run ever claims it.

**Agent heaps**

5. A person adds a heap they may edit items in to their agent heaps, and takes one out.
6. Starting a loop with heaps named adds those heaps to the person's agent heaps, and that loop takes work from
   those only. A loop started with none named takes work from all of the person's agent heaps; a person who has
   none gets their default heap added, which is where such a loop works today.
7. A heap made by a person's run from an item joins that person's agent heaps.
8. **An open turn is always in one of its holder's agent heaps.** So:
   - A send in a heap that isn't in the sender's agent heaps is refused, with a reason of its own. The same send can
     say "and add the heap", and then both happen together.
   - An item added to a heap that prepares, by a person whose agent heaps don't have it, is added unsent, and the
     answer says so.
   - Taking a heap out takes back every open turn the person holds there, in the same change. The person is shown
     those items first.
   - A person who can no longer edit in a heap (they left the team, were removed, or their account was turned off)
     loses the heap from their agent heaps, and their open turns there are taken back in the same change.
   - Archiving a heap takes its open turns back, as today.
9. At the upgrade, each person's agent heaps start as the heaps where they hold an open turn. An open turn whose
   opener isn't recorded is taken back.

**The held item**

10. A write to a held item is refused for everyone but its holder, and the refusal names the holder. That covers the
    item's context, fields, tags, steps and state, its comments, its questions and their replies, what blocks it,
    splitting it, moving it, and trying a stuck turn again.
11. The holder writes to a held item as a member writes to any item today. The holder's run writes what a run may
    today.
12. Any member who may send items in the heap may take a held item back. Taking back ends the turn, withdraws the
    questions the agent asked and stops its run, all as today. The item is then held by nobody.
13. These aren't writes to the item and stay open to every member: placing it by hand, since that is the heap's
    order; marking another item as blocked by it; renaming a tag it carries; editing the heap's context.
14. Everyone who may read an item reads all of a held item: its context, steps, comments, questions, turns and
    runs.

**What each person sees**

15. Wherever an item's agent state is given, the holder is given with it.
16. Waiting for me holds, of held items, only those the person holds: their open questions and their stuck turns.
    Items held by nobody wait for every member, as today.
17. The agents' queue a person reads is their own queue. What agents reached, as a list, is what was reached on
    turns the person held.
18. An item's own page shows its turns and runs to every member, with who held each and who ended it.
19. What agents cost, by heap and over time, stays as it is, for the same readers.

**Kept**

20. Adding a heap to a person's agent heaps and taking one out are in the audit log, seen by that person. A turn's
    audit entries are as today and name the holder. A refused write leaves no entry.

### Open for now

Limits the design leaves out, and what in use would show one is needed.

- **The heap's context is open to every member** while agents work from it. Needed if a change to it ever sends
  someone's agent somewhere its person didn't mean.
- **Any member takes back, any number of times.** Needed if take backs between teammates turn into a dispute the
  item's history doesn't settle.
- **Any member may send in a shared heap,** and so run an agent on the team's work. Needed if a team wants to say
  who may.
- **Placing a held item by hand is open,** so a teammate can change when an agent gets to it. Needed if that is
  used to hold someone's item back.
- **Admins get nothing extra** over a held item. Needed if a team can't release work because nobody who may take
  back is around, which can't happen while any member may.

### Scenarios

1. **Two loops, one heap.** Ada and Ben both run a loop in Website. Ada sends X. Ben's loop asks for work: X is not
   in his queue (4, 17), and he gets nothing. Ada's loop is off: X waits, shown as with Ada's agent and in no run
   (15). Ben may take it back (12).
2. **A teammate writes to a held item.** While Ada's run works on X, Ben saves an edit, adds a comment, and replies
   to the agent's question by its handle. All three are refused, naming Ada (10). The question was never in his
   Waiting for me (16).
3. **Taking a heap out with work in it.** Ada takes Website out of her agent heaps while X waits in her queue and Y
   is in a run. She is shown X and Y, confirms, and both turns are taken back (8). Y's run finds its turn ended at
   its next write and stops, as after any take back.
4. **The holder loses access.** An admin removes Ada from the team while her agent has X. Her turn on X is taken
   back in the same change (8), so X is held by nobody. Her run's next write is refused, since she is no longer a
   member.
5. **All the way, between stages.** Ada sends a note all the way. Her run reaches a defined task, and the next turn
   opens in the same transaction with Ada as holder (2). Ben's edit, sent a moment later, is refused (10): there was
   no gap.
6. **The holder is away with a review open.** Ada's agent asked for a review of a pull request, and Ada is away.
   The task is held and waits for her alone (16). Ben takes it back: the review request is withdrawn and the task
   is held by nobody (12). The pull request is where it was. Ben adds a line and sends the task, and it is his
   agent's (1).
7. **Changes asked by someone else.** Ada's agent took a note to a defined task and the turn ended. Ben reads the
   task and asks for changes. The new turn is Ben's (3), and his agent redoes it. If Website isn't in Ben's agent
   heaps, he is refused and offered to add it (8).
8. **A heap that prepares, two people.** Website prepares what's added. Ada adds a note: it goes to her agent (1).
   Ben, whose agent heaps are empty, adds one: it is added unsent, and he is told why (8).
9. **A run makes a heap.** Ada's run turns a big note in Website into a new heap, Launch, in the same team. Launch
   joins Ada's agent heaps (7), and the tasks her run adds there are hers when sent. Ben opens Launch and sends
   one: refused, offered to add Launch (8).
10. **The upgrade.** Before it, Ada's loop did everything sent in Website, three of Ben's sends included. After it,
    Ben's agent heaps are Website, and his three turns are his (9). Ada's loop, restarted with the same command,
    takes only her sends (4, 6). Ben's three items show as with Ben's agent and in no run. Ben starts a loop, or
    takes them back; so may Ada (12), who can then send them herself.

### Choices

- **The holder is the sender, not the first loop to claim.** Letting the first claim decide would keep one loop
  serving a team, but the sender wouldn't know whose machine and access the work gets.
- **The agent heaps are kept with the person, not given to each loop.** With flags alone nothing changes for the
  loop, but a send can't know whether any agent will take the item, and the item would sit held and untouched.
- **Taking a heap out takes the turns back, instead of leaving them to wait.** Left to wait, the items would stay
  held with no agent that could ever take them, and teammates would have to find and release each one.
- **Holding follows the open turn, with nothing stored and no unlock of its own.** A separate lock could be
  lifted while the agent works, but it would be a second state to keep in step with the turn, and take back
  already ends both.
- **The hold covers every write to the item, not only what a run reads.** A narrower hold would let a teammate
  retag or move a held item, at the cost of a list of exceptions each client has to explain.
- **Changes asked by another person make it that person's turn.** Keeping the first holder would send work to
  someone who didn't ask for it.

None of these is costly to reverse: each is a rule over turns that already record who opened them.

### Unproven mechanisms

None. Turns already record who opened them and runs whose they are, so every rule here is a check or a filter over
what is stored.

## 5. Interface

## 6. Stages

## Parked

Thoughts from a lower level than the step that met them. One line each, not discussed until their step.

- Where the person's agent heaps are set in each client.
- Whether a command-line client from before the upgrade, against an upgraded server, gets its named heaps added
  by the server or has to be upgraded too.
- How a client learns that a write would be refused before trying it, so it can show the item as read-only.

## Ideas

Outside the scope. Not commitments.

- Sending an item to a teammate's agent.
- A team's shared agent.
- Several agents per person, each with its own heaps.
