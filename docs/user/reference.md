# CLI reference

What `upheap --help` doesn't list in one place: where the CLI keeps its settings, the environment variables that
override them, and the exit codes. The commands and flags are in `upheap --help` and `upheap guide show`.

## Settings

The server address and the default heap are kept in `config.toml` under the platform's config directory.
`upheap auth login --server` and `upheap heap use` write it.

| Setting | File | Environment | Flag |
| --- | --- | --- | --- |
| The server's address | `config.toml` | `UPHEAP_SERVER` | `--server` |
| The heap to work in | `config.toml` | `UPHEAP_HEAP` | `--heap` |
| A personal token | | `UPHEAP_TOKEN` | |
| The run an agent writes in | | `UPHEAP_RUN` | |

A flag beats the environment, and the environment beats the file.

`config.toml` may also hold a `servers` table per server, which `upheap auth login` writes for a server behind a
sign-on proxy: [sso-proxy.md](sso-proxy.md). An older `upheap` can't read a file that has one.

`UPHEAP_TOKEN`, a personal token made on the web app's Account page ([tokens.md](tokens.md)), wins over the
keychain sign-in: when it is set, every command uses it and never opens a browser, except `auth login` and
`auth logout`, which manage the keychain sign-in. It goes only to the server `UPHEAP_SERVER` or the file names: while it
is set, a `--server` naming another one exits 2, `auth login` included.

With `UPHEAP_RUN` set to a run's ID, every request is made inside that run
([agents.md](agents.md#what-a-run-may-do)), and only to `UPHEAP_SERVER`: a `--server` naming another one exits 2,
whatever the sign-in.

## Naming things

An item is named by its key (`k3x9a`) within the heap in use, by `team/heap/key`, or by a link to it. A step is
its item and its number, `k3x9a.1`, and a question is `k3x9a.q1`. A heap is `team/heap`, or its slug alone when
only one of your teams has it. A document is its item and its number, `k3x9a.d1`.

## Documents

A document is Markdown published on an item, for people and agents to review. Everyone who can see the heap reads it in
the web app.

```
upheap doc add k3x9a --file plan.md       # publish it: prints k3x9a.d1 and its link
upheap doc revise k3x9a.d1 --file -       # the next version, from stdin
upheap doc show k3x9a.d1                  # the latest version; --version 1 for an earlier one, --blocks for its blocks
upheap doc diff k3x9a.d1                  # what changed from the version before; --from 1 --to 3 for any pair
upheap doc list k3x9a                     # the item's documents
upheap doc comments k3x9a.d1              # the comments, in threads; --since-version 2 for those since v2 was published
upheap doc comment k3x9a.d1 "Looks good"  # comment on the whole document; --block <KEY> for one block
upheap doc reply k3x9a.d1 c3 --file -     # reply in the thread of c3; the text is an argument or --file
upheap question doc-review k3x9a.d1 "The plan"   # an agent asks for a review of the latest version
```

An agent doing a task asks for a review of a document with `question doc-review`, with `--details-file` for what to
look at. The person answers on the document's page with Approve or Request changes, and comments on the document; the
agent reads them with `doc comments`, publishes the next version with `doc revise` and asks again, which is the next
round. `--document k3x9a.d1`, or the number alone, on `question ask`, `request`, `review` and `propose-done` makes the
question point at a document of the item, and `item show` and `question list` name it.

`doc diff` marks an added block `+` and a removed one `-`; a changed one is `~`, with `[-removed-]` and `{+added+}`
words, and each run of unchanged blocks is folded to one line. A diagram, chart or HTML block, or a big rewrite, shows
the old text and then the new in full. `--quiet` prints the blocks without the header, and `--json` the server's body.

The title is `--title`, or else the rest of the first `# ` line of the file. A published version never changes, so
`revise` adds a version and the earlier ones stay readable. An image the file names by a local path, `![mockup](./mockup.png)`, is uploaded by `add` and `revise`, and its path
is replaced by its address, `image:` and its hash, so the published source names it wherever it is read. A relative
path is from the file's folder, or the current folder with `--file -`. PNG, JPEG, GIF and WebP are accepted; SVG is
not. A source that already has `image:` addresses, as `doc show` prints it, publishes again with no upload. An
`image:` address the item has no image for is refused (`missing_image`), naming the address, and nothing is published:
put the image's file path back in its place, so `add` or `revise` uploads it, and publish again. A ` ```html `
block holds a mockup or widget: HTML with inline CSS and SVG, shown live in a sandboxed frame in the web app, where it
can't reach your session. Scripts don't run; interaction is CSS only (`:hover`, `:checked`, `<details>`). Every block
shows who published it above its frame. Images go in only as `data:` URLs, a block holds at most 256 KB (a bigger one
refuses the version, naming its line), and another info string, such as `text`, shows HTML as code. A ` ```mermaid `
block is drawn as a diagram in the web app; it can't turn on HTML labels or set its own CSS or fonts, and one that
loads an image from an address shows as its code. A ` ```chart ` block holds one JSON object with `type`, `x`,
`series` and `data` rows, and is drawn as a bar, line or pie chart; a broken one is refused, naming its line.
Optional are a `title`, `stacked` for bars, a series' `unit`, and `null` in a row for a gap; a chart has 1 to 8 series
and 1 to 1,000 rows, a pie has one series, at most 8 slices and no negative values, and a key it doesn't know is
refused. With `--quiet`, `add` and
`revise` print the document's name, and `show` prints the source alone, byte for byte when piped, to use as a script's
input. `upheap item show` and `doc list` list an item's documents, each with its comments: `3 comments, 1 new`, new
meaning since its latest version was published. The text of `doc comment` and `doc reply` is an argument or `--file`
(`-` for stdin), as for `comment add`.

Anyone in the heap's team comments on a document. A block's key comes from `doc show --blocks`. A comment is made on a
version, the latest unless `--version N` says (the block must be one of that version's), and is named `c3` in its
document. A reply goes in its comment's thread; a reply to a reply goes in the same thread. `doc comments` prints each
thread with its block quoted and its replies indented (`--since-version N` keeps the threads with a comment made at or after
the time version N was published, a reply included, whatever version it was made on); with `--quiet` it prints the threads' numbers, `c3` one per
line, and `comment` and `reply` print the new comment's number. Comments are never
changed or deleted.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Done |
| 1 | Anything else |
| 2 | Bad command line |
| 3 | Refused |
| 4 | Not signed in, not allowed, or not found (the server's `401`, `403` and `404`) |
| 5 | The server can't be reached |
| 6 | The local setup is broken: no keychain, no agent tool or one too old, a `UPHEAP_TOKEN` the server refuses, or a client certificate or key that can't be read or used |

When the server refuses a token, the message says whether it was revoked, has expired or isn't one the server
knows.
