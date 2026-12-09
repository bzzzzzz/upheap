# Signing in through a provider

Letting people sign in through an OpenID Connect provider (Okta, Microsoft Entra ID, Google Workspace, Keycloak), or
behind a sign-on proxy that signs them in for you, making it the only way in, filling teams from the provider's
groups, and having the provider push changes over SCIM. The variables named here are listed with their defaults in
[configuration.md](configuration.md).

## Setting up the provider

With the four `UPHEAP_OIDC_*` variables set, the sign-in and invite pages offer a button to sign in through the
provider, next to local accounts. Register this redirect URI at the provider, as a confidential web client using the
authorization code flow:

```
{BASE_URL}/api/v1/auth/oidc/callback
```

The provider must send a verified `email` claim (`email_verified: true`) in the ID token; a person without one is
refused. A first sign-in asks for a username and makes the account, also when `ALLOW_REGISTRATION` is `false`. A
person whose email already belongs to a local account is refused, not linked. People who sign in through the provider
have no password in Upheap: one such an account still has stored, from before resets refused provider accounts or
from another issuer, is refused as a wrong password. The server doesn't contact the provider at startup, so a
provider that is down never stops the server or local sign-in. Start with one setting missing and the server stops,
naming it.

With `UPHEAP_OIDC_PROVIDER_LOGOUT=true`, every sign-out in the web app (Account, and "Not you?" on the invite and
consent pages) also ends the person's session at the provider (OpenID Connect RP-Initiated Logout), so the next person
on a shared machine can't sign in as them with one click. Register `{BASE_URL}/login` at the provider as a post-logout
redirect URI, where it sends the person afterwards. With the setting on, the ID token of a provider sign-in is kept on
the session row until the person signs out or their sessions are ended (a password change or reset, or an operator
ending their sign-ins or turning the account off). An expired session's row goes, with the token, a few at a time as
people sign in. A provider without logout (Google, say) and a provider that is down just sign the person out of Upheap.
The CLI's sign-out is unchanged.

## Provider only

Set `UPHEAP_PASSWORD_SIGN_IN=false` and the provider is the only way in: the sign-in and invite pages show just its
button. A [sign-on proxy](#behind-a-sign-on-proxy) needs the setting too; its pages show no provider button, only
Try again. The server refuses password sign-in, sign-up (also through an invite link, and whatever
`ALLOW_REGISTRATION` says), asking for a password reset, setting a password with a reset link, and `upheap-server user
reset-link`. Joining
a team by invite link as a provider user keeps working.

At every startup with the setting off, the server ends the sign-ins of every local account (one with no identity at
the issuer configured now): its web sessions, OAuth sign-ins and personal tokens. Each account that had a live one
gets an entry in its account history saying how many ended and why; an account with nothing live gets none, so a
restart adds nothing. A sign-in an older instance still running with passwords on makes later is refused on each
request. Passwords stay in the database. A person who has a local account and signs in through the provider with its
email is refused, not linked, and is told to ask whoever runs the server.

This refusal (`email_taken`) comes with password sign-in on as well. When someone tells you of it, find the account
holding the address with `upheap-server user list`:

- **It is theirs.** They sign in with its password, or with a reset link you make
  ([accounts.md](accounts.md#resetting-a-password)) while password sign-in is on.
- **It is unconfirmed and someone else's**, such as an account registered under their address that never opened the
  mailed link. Free the address with `upheap-server user free-address <username>` or Free address on the Accounts page
  ([accounts.md](accounts.md#operators-and-accounts)); their next provider sign-in then works.
- **It is confirmed.** It can't be freed: whoever opened the link mailed to that address owns it. Talk to that
  account's owner. An account made while the server had no mail counts as confirmed too, so on a server without mail
  no account's address can be freed.

If the provider is down nobody can sign in, and people already signed in through it stay signed in. To let local
accounts in again, set the variable back to `true` (or unset it) and restart. They sign in with their passwords, and
make tokens again, since their old sign-ins and tokens ended. People who only have the provider have no password and
wait for it.

## Changing the issuer

An account is the provider's when it has an identity at the issuer configured now (`UPHEAP_OIDC_ISSUER`, or
`UPHEAP_PROXY_AUTH_ISSUER`). Move to a provider with another issuer, or to none, and the accounts of the old one are
local again: they can sign in with a password if they have one, ask for a password reset, which is how one without a
password gets back in, and you can [deactivate](accounts.md) them. A person who signs in through the new provider with
the same email is refused, not linked, as any local account is. Moving back to the old issuer makes them the
provider's again. With [provider only](#provider-only) on, the next startup ends the old issuer's accounts' sign-ins,
as it does for every local account, and their sessions and tokens stop working at once; each account's history says
so. They get back in only when you move back to the old issuer or, with an OpenID Connect provider, turn passwords
on; behind a sign-on proxy, where passwords must stay off, only moving back works.

The issuer is compared byte for byte, so a small edit (a trailing slash, another realm path) is a move to another
issuer too. When startup ends the sign-ins of accounts whose identities are all at another issuer, it logs a warning
with how many there are and the issuer configured now. Seeing it after an edit you didn't mean as a move says the
issuer value is wrong: put it back as it was. The sign-ins it ended stay ended.

## Behind a sign-on proxy

If your organisation already puts a single sign-on proxy in front of its apps (oauth2-proxy, Pomerium, an ingress with
OpenID Connect), Upheap can take the person from it instead of running its own sign-in. Set `UPHEAP_PROXY_AUTH_HEADER`,
`UPHEAP_PROXY_AUTH_ISSUER` and `UPHEAP_PROXY_AUTH_AUDIENCE` (all three or none), and `UPHEAP_PASSWORD_SIGN_IN=false`.
The server stops at startup, naming what is wrong, when only some of the three are set, when passwords are still on,
or when the `UPHEAP_OIDC_*` provider is set as well: it is one or the other.

**Every request must come through the proxy, and the server's port must not be reachable any other way.** Upheap trusts
the header. A forged token fails the signature check, but anyone who reaches the port directly skips the proxy's own
rules (who may use the app, multi-factor, session length), and can replay any ID token from that issuer for that
audience that leaked, until it expires. Bind the server to a private address, or firewall it so only the proxy can
connect. The proxy should replace the header on every request and never pass on one the browser sent. The server itself
accepts in the proxy's header only a token for the proxy's audience, and in the command-line client's header only one
for the client's ID, so a client's token can't reach what only the browser may do (make a personal token, approve a
client); the proxy should still replace its header. The server logs a warning at startup when `BIND_ADDR` isn't
loopback or a private address.

What the proxy forwards: the person's signed OpenID Connect ID token (RS256, as the common providers sign), in the
configured header, on every request. The issuer's discovery document must be reachable from the server, which fetches
the signing keys through it when it first needs them. Upheap checks the signature against those keys, the issuer, the
audience and the expiry. A request without a token that passes is refused, and the web app shows its sign-in page with a
Try again button. An issuer that is down matters only when keys have to be fetched: requests then fail with `503` until
it is back.

The first time a person comes through, the web app asks for a username and makes the account, also when
`ALLOW_REGISTRATION` is `false`. The ID token needs a verified email (`email_verified: true`), and no local account may
have that email: the person is refused, not linked. Accounts are matched on the issuer and the subject
(`UPHEAP_OIDC_SUBJECT_CLAIM`, `sub` by default), so an issuer you used before with `UPHEAP_OIDC_ISSUER` reaches the same
accounts. People have no password in Upheap.

Groups and teams work as in [Teams from groups](#teams-from-groups), from the groups claim of the ID token
(`UPHEAP_OIDC_GROUPS_CLAIM`): they sync once for each new token, and a proxy mints one at each sign-in or refresh, not
on every request. A token issued before one already synced leaves the teams as they are, so an older token someone
kept can't put them back in a team. [SCIM](#provisioning-over-scim) works as it does with the provider.

The CLI has two ways in, and you pick one.

- **Let bearer tokens through.** The CLI signs in at Upheap itself and sends `Authorization: Bearer` tokens, which skip
  the header. The proxy must let `/api` requests that carry that header through without its own sign-in, or the CLI
  can't work. `upheap auth login` opens its consent page in the browser, through the proxy like any page.
- **Turn on CLI sign-in.** The CLI signs in at the identity provider and sends the provider's tokens, so the proxy
  needn't let anything through unauthenticated but one request. Register a public native client at the provider: no
  secret, redirects to `http://127.0.0.1/*` on any port, refresh tokens (`offline_access`), and an ID token with the
  groups the browser's has. Turn on the device authorization grant for it too, and people can sign in with
  `upheap auth login --device` on a machine without a browser. Set `UPHEAP_PROXY_AUTH_CLI_CLIENT_ID` to its ID
  (the other settings are in [configuration.md](configuration.md)). Then have the proxy accept the provider's tokens in the two
  headers, ID token and access token, and pass the ID-token header on to Upheap as it is, and let
  `GET /api/v1/auth/oidc` through without a sign-in: that is how `upheap auth login` finds the client and the headers.
  People then follow [sso-proxy.md](../user/sso-proxy.md). The trust model is unchanged: Upheap checks the ID token
  against the provider's keys as it does the proxy's, and every request must still come through the proxy. A proxy
  that demands client certificates works too: people pass theirs with `--client-cert` and `--client-key`, and
  `--client-cert-for-provider` when the provider wants it as well.

Upheap holds no session in this mode, so it has nothing to end. With `UPHEAP_PROXY_AUTH_LOGOUT_URL` set, Sign out in the
web app (Account, and "Not you?" and "Use another account" on the invite and consent pages) sends the browser there, to
the proxy's sign-out. Without it, the web app has no Sign out.

## Teams from groups

The provider's groups can say who is in a team. Make the teams first (people make them in the app), then map each
team's slug to the groups whose members it has:

```sh
UPHEAP_OIDC_GROUP_TEAMS='{"ops": ["engineering", "sre"], "support": ["helpdesk"]}'
```

At each sign-in through the provider, the person joins the mapped teams their groups name, as members, and leaves
those their groups no longer name, whatever their role. Group names match exactly, capitals included. Groups give
membership only: admins are still made in the app. A mapped team takes no members added by hand and has no invite
links, and its link name can't change; it can still be renamed, and an admin can still remove a member (who comes back
at their next sign-in if their groups still name the team).

At the provider, send the person's groups in the ID token, under the claim `groups` or the one named by
`UPHEAP_OIDC_GROUPS_CLAIM`. For most providers that means a `groups` scope or a groups claim on the client: add the
scope to `UPHEAP_OIDC_SCOPES` where the provider needs it. A token that doesn't say, because the claim is missing or
is neither a list of strings nor one string, changes no membership and is logged as a warning. So does Microsoft Entra ID's overage, which
leaves the groups out of the token for a person in too many of them. An empty list is an answer: it takes the person out
of every mapped team. People who sign in with a password never change teams this way.

The server stops at startup, naming the setting or the slug, when the map is set without a provider, isn't a JSON
object of non-empty lists of strings, names a slug no team has, or names a personal team. If a sync takes a team's last
admin out, the team shows that it has no admin; see [Making a team admin](accounts.md#making-a-team-admin).

## When someone is removed at the provider

The provider is asked only at a browser sign-in, so removing someone there ends nothing in Upheap by itself: their web
sessions last until they expire, a command-line sign-in renews itself while it is used at least every 30 days, and a
personal token lasts until its expiry, which for a provider account is a year at most. Behind a sign-on proxy that
lets bearer tokens through, those tokens pass the proxy too.

A provider account's command-line sign-in ends 90 days after it started, however often it is used: then the person
runs `upheap auth login` again. That goes through the browser, but a web session still open there approves it without
asking the provider. So with nothing done in Upheap, a removed person's command-line access ends at the latest 90 days
after their web sessions do, which last `SESSION_TTL_DAYS` ([configuration](configuration.md)). A local
account's sign-in has no such limit.

A provider account's command-line sign-in ends 90 days after it started, however often it is used: then the person
runs `upheap auth login` again. That goes through the browser, but a web session still open there approves it without
asking the provider. So with nothing done in Upheap, a removed person's command-line access ends at the latest 90 days
after their web sessions do, which last `SESSION_TTL_DAYS` ([configuration](configuration.md)). A local
account's sign-in has no such limit.

With [SCIM](#provisioning-over-scim), the provider's deactivation ends all of them at once. Without it, an operator does
it on the Accounts page or in the shell (see [Operators and accounts](accounts.md#operators-and-accounts)):

- End sign-ins ends every web session, command-line sign-in and personal token. The person can sign in again through
  the provider.
- Deactivate ends them and refuses every later sign-in, the provider's included, until Reactivate.

## Provisioning over SCIM

Groups arrive at sign-in, so a person taken out of a group, or out of the organisation, keeps their teams until they
sign in again. With SCIM the provider pushes its users, groups and deactivations to Upheap as they change. Set
`UPHEAP_SCIM_TOKEN` (the server stops at startup if it is shorter than 32 characters, or neither the provider nor the sign-on proxy is set up) and
give the provider:

- the base URL `{BASE_URL}/scim/v2`, and
- the token as a bearer token: `Authorization: Bearer <token>`. Rotating it is changing the setting and restarting.

Each user's `externalId` must be the person's OpenID Connect subject, the value of the ID token claim
`UPHEAP_OIDC_SUBJECT_CLAIM` names (`sub` by default): that is how a pushed user is matched to an account, never by email
or user name. A pushed person with no account yet gets their teams when they first sign in; a push never makes an
account. A pushed group matches a group in `UPHEAP_OIDC_GROUP_TEAMS` by its
`displayName` or its `externalId`, so the same map works whether the token carries names or IDs. List each group once, in the form the
provider pushes it: a team follows the pushes only once every group it lists has been pushed. Members join and leave
the mapped teams as the push arrives, with the same entries in the team's activity as at sign-in. Each mapped team is decided on
its own. A team is pushed once the provider has pushed every one of its groups. For a pushed team, a pushed person's
membership follows the groups the provider says, at each push and at sign-in instead of the ID token. A team with a group
not pushed yet is left alone by pushes, and a sign-in syncs it from the ID token as without SCIM. If the
provider deletes or renames one of a team's groups, that group's members leave the team unless another of its groups holds them, and it follows the ID token again. If the provider pushes several users with
one `externalId`, they are one person: deactivated only when all are, and in the groups of the active ones.

When the provider deactivates a person, or deletes them, they leave every mapped team and lose every sign-in at once:
web sessions, command-line sign-ins and personal tokens end. Their account, personal team and other teams stay. While
the provider keeps them deactivated they can't sign in to Upheap by any means, a password reset included; turning
them back on at the provider lets them sign in as usual.

The provider's pushes are stored, so a group mapped later already has its members.

### Okta

1. In the Okta admin console, go to Applications, Browse App Catalog, and add **SCIM 2.0 Test App (Header Auth)**, or
   create an app integration and enable SCIM provisioning on its General tab.
2. On the Provisioning tab, choose Integration and set SCIM connector base URL to `{BASE_URL}/scim/v2`, Unique
   identifier field for users to `userName`, and tick Push New Users, Push Profile Updates and Push Groups.
3. Set Authentication Mode to HTTP Header and paste the token as the Authorization header's value, with `Bearer ` in
   front. Use Test Connector Configuration to check it.
4. Under To App, enable Create Users, Update User Attributes and Deactivate Users.
5. In the app's attribute mappings (Profile Editor, Directory), map `externalId` to `user.id`, the same value as the
   `sub` of the ID token Okta sends Upheap. Leave `userName` as it is.
6. Assign the people, and on the Push Groups tab push the groups your `UPHEAP_OIDC_GROUP_TEAMS` names.

### Microsoft Entra ID

1. Register a single-tenant app for the sign-in, and set `UPHEAP_OIDC_SUBJECT_CLAIM=oid`. The issuer is
   `https://login.microsoftonline.com/<tenant-id>/v2.0`. Entra's `sub` is different for each app and SCIM can't carry
   it, but `oid`, the person's object ID, can be pushed. Until a person has signed in once through the provider after
   the switch, SCIM pushes don't reach their account, so ask everyone to sign in once.
2. In the Enterprise application, go to Provisioning, set the mode to Automatic, Tenant URL to
   `{BASE_URL}/scim/v2?aadOptscim062020` and Secret Token to the token. The `aadOptscim062020` flag makes Entra follow
   the SCIM standard more closely, sending `active` as `true` or `false`. Without it Entra sends the strings `"True"`
   and `"False"`, which Upheap reads too, so an app set up before the flag keeps working.
3. In the attribute mappings for users, map `externalId` to `objectId`: Entra's default maps it to `mailNickname`.
   Keep `userName` as it is, and keep the group mapping on. The groups claim must carry the IDs or names that
   `UPHEAP_OIDC_GROUP_TEAMS` lists.
4. Assign the people and the groups, and start provisioning.
