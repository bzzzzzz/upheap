# Running Upheap

For whoever runs an Upheap server: from nothing to a running system, and what to set up next. One binary,
`upheap-server`, serves the API and the web app, on SQLite, MySQL or Postgres. Using Upheap once it runs is in the
[user's guide](../user/README.md).

## 1. Start it

Pick one of three ways. Each ends with the server on `http://localhost:8080`.

With Docker, on SQLite kept on a volume:

```sh
docker compose up --build
```

From a release, a static binary with the web app inside. It isn't in Homebrew; `brew install` is for the CLI. Pick
the target for your platform: `aarch64-apple-darwin` for macOS with Apple silicon, or `x86_64-unknown-linux-musl` or
`aarch64-unknown-linux-musl` for Linux. Download it and check that Upheap's release workflow built it, from a tag;
the check needs the [GitHub CLI](https://cli.github.com) signed in:

```sh
target=x86_64-unknown-linux-musl
base=https://github.com/bzzzzzz/upheap/releases/latest/download
curl -fsSLO "$base/upheap-server-$target.tar.gz"
gh attestation verify "upheap-server-$target.tar.gz" -R bzzzzzz/upheap \
  --cert-identity-regex '^https://github\.com/bzzzzzz/upheap/\.github/workflows/release\.yml@refs/tags/v'
```

Without `gh`, check it against the release's checksums instead. A published release can't be changed, so this
catches a damaged download, but it doesn't prove where the archive was built:

```sh
curl -fsSLO "$base/SHA256SUMS"
grep " upheap-server-$target.tar.gz\$" SHA256SUMS | sha256sum -c   # on macOS: shasum -a 256 -c
```

Once the check passes, unpack it and start it:

```sh
tar -xzf "upheap-server-$target.tar.gz" upheap-server
./upheap-server --version   # upheap-server <version>
DATABASE_URL="sqlite://heap.db?mode=rwc" BASE_URL=http://localhost:8080 ./upheap-server
```

From source (Rust 1.95+, Node 24+):

```sh
(cd web && npm ci && npm run build)
DATABASE_URL="sqlite://data/heap.db?mode=rwc" BASE_URL=http://localhost:8080 LOG_FORMAT=pretty \
  cargo run --release -p server
```

The server needs two settings, `DATABASE_URL` and `BASE_URL`. It runs its migrations when it starts.

## 2. Check it's up

The server listens only after it has connected to the database and run its migrations. From then on `/healthz`
answers `200` while the process is up, and `/readyz` answers `200` when the database answers. Point a startup or
readiness probe at `/readyz`.

```sh
curl -i http://localhost:8080/readyz
```

Then open the address in a browser and create the first account. Registering makes the person's own team and a
first heap.

## 3. Put it in production

1. **TLS.** Put a TLS-terminating reverse proxy in front and set `BASE_URL` to its `https://` address. Cookies are
   `Secure` and `__Host-` prefixed unless `BASE_URL` starts with `http://`. If the proxy must reach Upheap over TLS too, have the server
   serve HTTPS itself: [Serving HTTPS](configuration.md#serving-https). The proxy must not add `X-Frame-Options: DENY`
   or its own `frame-ancestors` or `Content-Security-Policy` to responses under `/api/v1/` or to `/mermaid-frame.html`,
   or remove `Access-Control-Allow-Origin` from those under `/assets/`, or the HTML blocks of documents show blank and
   their diagrams show as code. Nothing else has to be set up for them. The proxy's request log holds working reset and
   invite links: limit who reads it, and mask them where it can
   ([Request logs hold sign-in links](operations.md#request-logs-hold-sign-in-links)).
2. **The database.** SQLite is enough for a small team. For more, point `DATABASE_URL` at Postgres
   (`postgres://user:pass@host/db`) or MySQL (`mysql://user:pass@host/db`). MySQL needs row-based or mixed binary
   logging (`binlog_format`, ROW by default), because SCIM user writes run at READ COMMITTED. On Postgres and
   MySQL you can run several servers against one database: servers starting together take turns applying the
   migrations. Run one server on SQLite.
3. **A proxy in front.** The server protects itself from slow clients: it closes a connection that hasn't sent its
   first request within 10 s, or hasn't finished a TLS handshake in 10 s. An idle connection, HTTP/1 or HTTP/2, is
   closed `UPHEAP_IDLE_TIMEOUT_SECS` after its last request. That is 620 s by default, longer than the 600 s Google's
   load balancers keep an idle connection, so the server never closes one a proxy is about to reuse. HTTP/2 clients
   (TLS mode only) are also pinged and closed when they stop answering. Without a proxy, set
   `UPHEAP_IDLE_TIMEOUT_SECS=10`, so a client that has sent one request can't hold its connection for long. It serves
   at most `UPHEAP_MAX_CONNECTIONS` connections at once ([configuration.md](configuration.md)), closing any past
   that. Per-IP connection and request limits, and buffering slow uploads, are the proxy's job. Without one, a flood
   of connections from a single address can fill the cap and lock everyone else out.
4. **Sign-ups.** Registration is open by default. Set `ALLOW_REGISTRATION=false` once your people are in; a team
   admin's invite link still lets a new person create an account.

## 4. Know what agents trust you with

People who run an agent loop (`upheap work run`) let it act on their machine, as them, on what the server sends: the
heaps' contexts, the items and their comments, and which text is marked as theirs. Whoever controls the server can
steer every one of those agents, so keep the server, its database and its admin accounts as safe as the machines
of the people who use it. What a run can reach, and what its owner should do about it, is in
[What a run can reach, and who can steer it](../user/agents.md#what-a-run-can-reach-and-who-can-steer-it).

## 5. Set up what you need

| To | Read |
| --- | --- |
| See every setting and its default | [configuration.md](configuration.md) |
| Let people sign in through Okta, Entra ID or another OpenID Connect provider, or behind a sign-on proxy, fill teams from its groups, or have it push changes over SCIM | [sign-in.md](sign-in.md) |
| Send mail, so people reset their own passwords and confirm their addresses | [mail.md](mail.md) |
| Run scheduled work from a tick, and give the server a Jira Cloud account so people can mirror heaps to Jira epics | [configuration.md](configuration.md), [Scheduled work](operations.md#scheduled-work) |
| Make a reset link, give a team an admin, or become an operator with the Accounts page | [accounts.md](accounts.md) |
| See how we run our own production on Cloud Run with Neon, as a worked example | [operations.md](operations.md) |
