# Using Upheap

For someone using Upheap from the command line, alone or with agents: from nothing to a ranked list, and then to
an agent working it. It needs a running server; starting one is in the [operator's guide](../operator/README.md).
The web app explains itself, so nothing here walks through its screens.

## 1. Install the CLI

`upheap` talks to a running server over its API. On macOS with Apple silicon:

```sh
brew install bzzzzzz/tap/upheap
```

On Linux (x86_64 or aarch64), a static binary with no system dependencies. Download it and check that Upheap's
release workflow built it, from a tag; the check needs the [GitHub CLI](https://cli.github.com) signed in:

```sh
arch=$(uname -m)   # x86_64 or aarch64
base=https://github.com/bzzzzzz/upheap/releases/latest/download
curl -fsSLO "$base/upheap-$arch-unknown-linux-musl.tar.gz"
gh attestation verify "upheap-$arch-unknown-linux-musl.tar.gz" -R bzzzzzz/upheap \
  --cert-identity-regex '^https://github\.com/bzzzzzz/upheap/\.github/workflows/release\.yml@refs/tags/v'
```

Without `gh`, check it against the release's checksums instead. A published release can't be changed, so this
catches a damaged download, but it doesn't prove where the archive was built:

```sh
curl -fsSLO "$base/SHA256SUMS"
grep " upheap-$arch-unknown-linux-musl.tar.gz\$" SHA256SUMS | sha256sum -c
```

Once the check passes, unpack it:

```sh
mkdir -p ~/.local/bin
tar -xzf "upheap-$arch-unknown-linux-musl.tar.gz" -C ~/.local/bin upheap
```

`~/.local/bin` must be on your `PATH`; some distributions add it only if it existed when you logged in.

## 2. Sign in

```sh
upheap auth login --server https://upheap.example.com
```

It opens the browser, you sign in there, and the sign-in goes in the keychain. The CLI never sees your password.
The sign-in renews itself while you use it at least every 30 days. If you sign in to Upheap through your organisation's
provider, it ends 90 days after you last signed in through it in the browser all the same, and the CLI asks you to
run `upheap auth login` again.
On Linux the keychain is the Secret Service, so a desktop keyring (GNOME Keyring or KWallet) must be running. On a
machine with no browser or no keyring, use a personal token: [tokens.md](tokens.md). Behind a sign-on proxy, where
personal tokens don't work, sign in with `upheap auth login --device` instead ([sso-proxy.md](sso-proxy.md#without-a-browser)).

## 3. Pick a heap

A heap is one ranked list. You have a personal one from the start.

```sh
upheap heap list
upheap heap add "Website"        # in your personal team; --team infra for a shared one
upheap heap use website          # the default for the commands that follow
```

That default is the command line's own. The web app has its own default heap, which you set in the heap's Settings.

Every team has one root heap, named after the team (your personal team's is the personal one), and every other heap
sits under it, down to 16 levels; a team has up to 1,000 heaps, archived ones counted. A new heap goes under the root
unless you name a parent:
`upheap heap add "Runbooks" --parent infra/ops`, or `upheap heap edit infra/runbooks --parent infra/ops` for one that
exists. Renaming the team renames its root, which can't be renamed, archived or put under another heap.
`upheap heap list` shows each heap under its parent and marks the root, and `upheap heap show` names its parent and the
heaps under it.
In the web app an admin sets the parent in the heap's Settings, under General, and a heap's Open list starts with the
heaps under it. `upheap item list infra/ops --children direct` lists the heap together with the items of the heaps
directly under it, ranked by your heap priorities, each of theirs marked with its heap; a saved view can keep it.
In the web app, the same is Filters → Show → "Heaps under it", and a row's heap name there, as on All items, opens
that heap's own list.

`upheap heap archive infra/ops` makes a heap read-only. One with active heaps under it is refused, naming them, until
you add `--with-descendants`, which archives them too. `upheap heap unarchive` makes it writable again, with the heaps
that went with it. The web app asks first before archiving a heap that has heaps under it, and archives them with it.
Only a team's admins can do either. Archiving takes back any turn an agent has in those heaps,
and unarchiving doesn't hand it back.

A team's admin can add you to the team directly, and your email shows to its members only once you act in it. The web
app tells you under the bell, at the top of the navigation, with links to the team and to Leave team…; press Seen when
you've read it. To leave,
use Leave team on the team's page; tick "Don't let this team add me again" to stop its admins adding you back. You can
lift that under Account, Teams you blocked, or by joining through one of the team's invite links.

In the CLI, `upheap team leave infra` leaves the team, and with `--block` also blocks it. `upheap team blocks` lists the
teams you blocked, and `upheap team unblock infra` lifts a block. `upheap notification list` shows your
notifications, and `upheap notification seen <ID>` (or `--all`) marks them seen, as Seen does under the bell;
`upheap question list` ends with how many are new.

## 4. Put everything in

Add items as they come up, each with how much it's needed and whatever else you know. Only the title is required.

```sh
upheap item add "Rotate the staging certs" --need expected --effort s --due next-week
upheap item add "Order the new certificate" --task --step "Order it" --step "Install it"
upheap item add "Renew the domain" --reminder 2027-03-12   # out of the list until that date
```

A note is a thought or a piece of work, a task is work with a checklist, and a reminder stays out of the list
until its date.

## 5. Read the ranking

```sh
upheap item list                 # the heap, most important first, with why each item is where it is
upheap item list --all-heaps     # every heap you can use, in one list
upheap item show k3x9a
```

The top is what matters now. Each line says what put the item there. What the ranking weighs, and how to move an
item when you disagree with it, is in [ranking.md](ranking.md).

## 6. Work the list

```sh
upheap item start k3x9a
upheap step tick k3x9a.1
upheap item block k3x9a --reason "Waits for the vendor's quote"
upheap item done k3x9a
```

Nothing is deleted: work that won't happen is closed as won't do, and a closed item can be reopened for a week.

## 7. Hand work to an agent

An agent tool you already have, Claude Code or GitHub Copilot CLI, can prepare your notes and do your tasks on
your own machine. It asks you when it needs you and waits for your review before anything is closed.

```sh
upheap work run --tool claude --root ~/agent-runs
upheap item send k3x9a           # this item, one step further
upheap question reply k3x9a.q1 --pick Internal
```

The setup, what a run may do and the flags are in [agents.md](agents.md).

## More

| To | Read |
| --- | --- |
| See every command and flag | `upheap --help`, `upheap <command> --help`, or `upheap guide show` for all of it in one read |
| Understand why an item ranks where it does | [ranking.md](ranking.md) |
| Run an agent loop | [agents.md](agents.md) |
| Sign in on a machine with no browser | [tokens.md](tokens.md), or [sso-proxy.md](sso-proxy.md#without-a-browser) behind a sign-on proxy |
| Sign in to a server behind a single sign-on proxy | [sso-proxy.md](sso-proxy.md) |
| Mirror a heap into a Jira epic | [jira.md](jira.md) |
| Use Upheap from a Claude Code conversation | [claude-code.md](claude-code.md) |
| Look up the config file, the environment variables or the exit codes | [reference.md](reference.md) |
