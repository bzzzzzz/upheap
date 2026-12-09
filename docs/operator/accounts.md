# Accounts

What whoever runs the server does for people: reset links, a team with no admin, and the operator role with the
Accounts page and the commands behind it. Every command here takes the same environment variables as the server
([configuration.md](configuration.md)).

## Resetting a password

With mail set up, a user who forgot their password asks for a reset link on the sign-in page and gets it by mail. Without
mail, or when the mail doesn't come, whoever runs the server makes a one-time reset link for them with a command; the
command works with mail too. The user opens the link, sets a new password and is signed in. Someone who signs in
through the provider has no password in Upheap and can't get one this way: asking by mail sends nothing (the page
answers as for any address), the command refuses them, and a link made for them earlier (while the server had no
provider, say) is cancelled when they try to use it.
The command takes the same environment variables as the server (at least `DATABASE_URL` and `BASE_URL`):

```sh
upheap-server user reset-link sam          # a username or an email address
docker compose exec upheap upheap-server user reset-link sam
```

It prints the link, `{BASE_URL}/reset/…`, alone on stdout, and on stderr whom it is for and when it ends (it works
once, for 60 minutes). A newer link for the same user cancels the earlier one. It runs no migrations and starts no
server, so run it once the server of the same version has started. Exit codes: `0` made, `2` wrong arguments, `3` no
such user, `4` the account signs in through the provider, `5` the database can't be reached, `1` anything else, a database a version behind included.

## Making a team admin

A team whose groups took out its last admin has nobody who can make another. Whoever runs the server makes a member an
admin with a command, which takes the same environment variables as the server (at least `DATABASE_URL` and `BASE_URL`):

```sh
upheap-server team make-admin ops sam          # the team's link name, a username
docker compose exec upheap upheap-server team make-admin ops sam
```

It prints `@sam is now an admin of Ops.`, or says they already are. The person must be a member of the team. The
change is in the team's Activity, marked as made by whoever runs the server. It runs no migrations and starts no
server, so run it once the server of the same version has started. Exit codes: `0` done, `2` wrong arguments, `3` no
such team, no such user or not a member (the message says which), `5` the database can't be reached, `1` anything
else, a database a version behind included.

## Agents when someone loses access

Removing someone from a team, their leaving it, the provider's groups taking them out of it, and turning their account
off (an operator, or SCIM) take back the open turns their agent holds in the team's heaps (every heap, for an
account turned off), whether a run is going or not, and take those heaps out of their agent heaps. Turning the account
back on, or rejoining the team, restores neither. An operator ending an account's sign-ins takes back the open turns
too, but keeps the agent heaps, and so does a startup with password sign-in off for every local account
([sign-in.md](sign-in.md#provider-only)).

## Operators and accounts

An operator of the server has the **Accounts** page in the web app: every account with its state and last sign-in, and
for a local account Deactivate, Reactivate and Make reset link, and Free address while its address is unconfirmed, for a
provider account Deactivate and Reactivate when SCIM isn't set up, for every account but your own End sign-ins, and each account's History. With SCIM, Deactivate isn't
offered for a provider account, since the provider turns them off, but Reactivate undoes an operator's earlier
turn-off. The changes take the browser sign-in only: a personal token or a command-line sign-in can read the list but
not change an account or make a reset link, so a token in CI or an agent on the operator's machine can't take over
another account. Only the server's shell makes an operator, so nobody can grant the role from the web:

```sh
upheap-server user make-operator sam          # a username or an email address
upheap-server user remove-operator sam
docker compose exec upheap upheap-server user make-operator sam
```

They print `@sam is now an operator.` or `@sam is no longer an operator.`, or say it was so already and change nothing.
Taking the role away takes effect on the person's next request. The same commands list and turn accounts off and on,
which the page does too:

```sh
upheap-server user list                       # one tab-separated line for each account, with a header
upheap-server user deactivate sam             # a provider account only when SCIM isn't set up
upheap-server user reactivate sam
upheap-server user end-sign-ins sam           # any account, an operator's own included
upheap-server user free-address sam           # a local account whose address is unconfirmed only
```

`user list` prints the username, name, email, `local` or `provider`, `confirmed`, `unconfirmed` or `not verified` (a
local account while the server has no mail, where nobody checks an address), `active` or
`deactivated`, `operator` for an operator, and the last sign-in in UTC or `never`. `user deactivate` ends every sign-in
of the account (web sessions, command-line sign-ins and personal tokens), keeps its items, teams and memberships,
takes back what the person's agent holds ([Agents when someone loses access](#agents-when-someone-loses-access)), and
prints `Deactivated @sam. 3 sign-ins ended.`; the person then can't sign in until `user reactivate`, which restores
nothing that ended. `user deactivate` refuses an account that signs in through the provider while SCIM is set up,
since the provider turns those off; `user reactivate` takes only an operator's turn-off back, never the provider's. See
[When someone is removed at the provider](sign-in.md#when-someone-is-removed-at-the-provider).
`user end-sign-ins` ends every web session, command-line sign-in and personal token of any account, local or provider,
keeps the account on, takes back the open turns the person's agent holds (their agent heaps stay), and prints `Ended 3
sign-ins of @sam.`; the person can sign in again and make new tokens. `user free-address` takes the address off an
account that never confirmed it, such as one someone registered under another person's address, so that person can
register it or sign in with it through the provider ([sign-in.md](sign-in.md#provider-only)). The address
becomes `<account id>@freed.invalid`, which no mail reaches, the account's mailed links stop working, and it prints
`Freed sam@example.com from @sam. The account can't sign in until its owner gives a new address.` The account keeps
its items and teams; its owner, signing in with the password, gives a real address on the Check your mail card. It
refuses a confirmed address, since whoever opened the link mailed there owns it, and so an account made while the
server had no mail, which counts as confirmed; and a provider account, which the provider manages. Every change is in
the account's history. The
commands take the same environment variables as the server (at least `DATABASE_URL` and `BASE_URL`), run no migrations
and start no server, so run them once the server of the same version has started. Exit codes: `0` done, or already so,
`2` wrong arguments, `3` no such user, `4` the account signs in through the provider and SCIM is set up
(`deactivate`), or signs in through the provider at all (`free-address`), `5` the database can't be reached, `6` the
address is confirmed (`free-address` only), `1` anything else, a database a version behind included.

## Password guessing

The server limits sign-in attempts per address and per username and bounds password hashes
(`UPHEAP_PASSWORD_HASH_LIMIT`; a sign-in that waits more than 5 s for one gets `503`), but neither stops one client
trying a password on many accounts, or crowding out real sign-ins.
Rate-limit `POST /api/v1/auth/login` and `POST /api/v1/auth/register` per client at the reverse proxy, as in the nginx
example in [Mail](mail.md#setting-it-up).
