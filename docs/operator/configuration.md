# Configuration

Every setting of `upheap-server`, once: an environment variable each, with its default and what it means. The
server commands (`upheap-server user …`, `team …`, `mail test`) read the same variables. How to set up what the
longer ones turn on is in [sign-in.md](sign-in.md) and [mail.md](mail.md); our own production's values are in
[operations.md](operations.md#production-setup).

| Variable | Default | Meaning |
| --- | --- | --- |
| `DATABASE_URL` | required | `sqlite://path?mode=rwc`, `mysql://…` or `postgres://…` |
| `DATABASE_MAX_CONNECTIONS` | `5` | Most database connections the server keeps open. Size it to the database's limit divided by the instances that may run. In-memory SQLite always keeps one |
| `DATABASE_CONNECT_DEADLINE_SECS` | `45` | How long startup keeps retrying the database, with backoff from 1 s to 8 s, before the server exits with the last error. `0` tries once. The last try can start just before the deadline and take 10 s, so keep it that much and the migrations' time under the startup probe's limit. On MySQL, waiting for another server's migrations can add up to 30 s |
| `BASE_URL` | required | Public URL. Cookies are `Secure`, with names prefixed `__Host-`, unless it starts with `http://`. With `https://`, every response carries `Strict-Transport-Security` for a year (without `includeSubDomains`) |
| `BIND_ADDR` | `0.0.0.0:8080` | Listen address |
| `TLS_CERT_FILE` | none | The PEM certificate chain file. With `TLS_KEY_FILE` the server serves HTTPS on `BIND_ADDR`. Set both or neither. See [Serving HTTPS](#serving-https) |
| `TLS_KEY_FILE` | none | The PEM private key file, unencrypted |
| `UPHEAP_MAX_CONNECTIONS` | `512` | The most connections served at once, counted from accept, before any TLS handshake. One past it is closed at once. Keep it under the process's open-file limit (`ulimit -n`) with room for the database connections |
| `UPHEAP_IDLE_TIMEOUT_SECS` | `620` | How long a connection may go without a request before it is closed; for HTTP/1 also how long a request's headers may take. Keep it above the idle timeout of any proxy in front; without a proxy, set it short, such as `10` |
| `ALLOW_REGISTRATION` | `true` | Set to `false` to close sign-ups; a team admin's invite link still lets a new person create an account |
| `UPHEAP_PASSWORD_SIGN_IN` | `true` | Set to `false` to make the provider, or the sign-on proxy, the only way to sign in. Needs the `UPHEAP_OIDC_*` provider or the `UPHEAP_PROXY_AUTH_*` proxy, or the server stops. Must be `false` with the proxy. See [Provider only](sign-in.md#provider-only) |
| `SESSION_TTL_DAYS` | `30` | How long a sign-in lasts |
| `UPHEAP_PASSWORD_HASH_LIMIT` | the number of CPUs | The most password checks and hashes the server runs at once. Each takes about 19 MiB, so keep the limit times 19 MiB well inside the instance's memory. A sign-in, sign-up, password change or reset, or address change that waits more than 5 s for one gets `503` with `Retry-After` |
| `UPHEAP_DOCUMENT_IMAGE_MAX_BYTES` | `5242880` | The most bytes an image in a document may have (5 MiB). A larger upload is refused. On MySQL, `max_allowed_packet` must be larger. A document's source is at most 1 MB, whatever is set |
| `UPHEAP_DOCUMENT_MAX_IMAGES` | `20` | The most different images one version of a document may name |
| `UPHEAP_ITEM_MAX_IMAGES` | `100` | The most images one item may store. Every stored image counts, whether a version names it or not, and an unused one stays until you [remove it](operations.md#removing-unused-document-images), so an item at the limit takes no new images. Uploading an image the item has already still works |
| `UPHEAP_ITEM_IMAGES_MAX_BYTES` | `104857600` | The most bytes the images of one item may take together (100 MiB). Counted and kept as the line above says |
| `LOG_FORMAT` | `json` | `json` or `pretty`; levels via `RUST_LOG` |
| `MAIL_URL` | unset | Where mail goes: `smtps://user:pass@host:465`, `smtp://user:pass@host:587` (STARTTLS), or for development `file:///dir` or `log:`. With an `https://` `BASE_URL` and password sign-in on, `file://` and `log:` log a warning at startup: the reset, confirmation and email change links are written there instead of sent. The `.eml` files are readable only by the server's user. Unset means no mail |
| `MAIL_FROM` | unset | The sender, `Upheap <upheap@example.com>`. Required with `MAIL_URL` |
| `UPHEAP_OIDC_ISSUER` | none | The issuer URL of an OpenID Connect provider (Okta, Google Workspace, Keycloak…), exactly as the provider names itself, trailing `/` included. Must be `https://`, or `http://` on a loopback host (`localhost`, `127.0.0.0/8`, `::1`), or the server stops. Set it with the next three, or none of the four |
| `UPHEAP_OIDC_CLIENT_ID` | none | The client ID the provider gave Upheap |
| `UPHEAP_OIDC_CLIENT_SECRET` | none | The client secret the provider gave Upheap |
| `UPHEAP_OIDC_LABEL` | none | What the sign-in button calls the provider: "Sign in with Acme SSO" |
| `UPHEAP_OIDC_SCOPES` | `openid email profile` | Space-separated scopes to ask for; `openid` is always asked |
| `UPHEAP_OIDC_GROUP_TEAMS` | none | A JSON object from team slug to the list of provider groups whose members the team has: `{"ops": ["engineering", "sre"]}`. Needs the provider or the sign-on proxy. See [Teams from groups](sign-in.md#teams-from-groups) |
| `UPHEAP_OIDC_GROUPS_CLAIM` | `groups` | The ID token claim that lists a person's groups. Only read when `UPHEAP_OIDC_GROUP_TEAMS` is set. Also names the claim of the sign-on proxy's ID token |
| `UPHEAP_OIDC_SUBJECT_CLAIM` | `sub` | The ID token claim an account is matched on. Set `oid` for Microsoft Entra ID, so SCIM can link people. Existing accounts move over at their next sign-in. Also names the claim of the sign-on proxy's ID token. The claim must be stable and never given to another person: `sub` or `oid`, not an email or user name: `email`, `preferred_username`, `upn`, `name` and `nickname` stop the server, and any other value than `sub` or `oid` logs a warning at startup. Accounts move from `sub` to another claim, but not back: after changing from an editable claim to `sub` or `oid`, people whose accounts were matched on it can't sign in to them with the provider |
| `UPHEAP_OIDC_PROVIDER_LOGOUT` | `false` | `true` also signs a person out at the provider when they sign out of the web app, if the provider supports RP-initiated logout. Needs the provider |
| `UPHEAP_PROXY_AUTH_HEADER` | none | The header a sign-on proxy in front of the server puts the person's signed ID token in, such as `X-AUTHN-ID-TOKEN`; it can't be `Authorization` or `Cookie`, or the server stops. Set it with the next two, or none of the three; the server stops at startup naming the one that is missing. Needs `UPHEAP_PASSWORD_SIGN_IN=false`, and can't be set with the `UPHEAP_OIDC_*` provider. See [Behind a sign-on proxy](sign-in.md#behind-a-sign-on-proxy) |
| `UPHEAP_PROXY_AUTH_ISSUER` | none | The issuer URL of the ID tokens, exactly as their `iss` claim has it, trailing `/` included. Must be `https://`, or `http://` on a loopback host, or the server stops. The server finds the issuer's keys through its discovery document |
| `UPHEAP_PROXY_AUTH_AUDIENCE` | none | The audience (`aud`) the ID tokens are for: the proxy's client ID at the issuer |
| `UPHEAP_PROXY_AUTH_LOGOUT_URL` | none | An absolute `http` or `https` URL that Sign out sends the browser to, such as the proxy's sign-out page. Unset, the web app has no Sign out. Needs the three above, or the server stops |
| `UPHEAP_PROXY_AUTH_CLI_CLIENT_ID` | none | The public client (no secret) you register at the provider for the `upheap` command-line client. Set, the server also accepts ID tokens whose audience is this client ID, in the header below, and publishes these CLI settings at `GET /api/v1/auth/oidc`. Unset, only the proxy's tokens are accepted. Can't be `UPHEAP_PROXY_AUTH_AUDIENCE`, or the server stops: one registration can't serve both, since the client's tokens would then pass as the proxy's, so register a separate public client for the command-line client. Needs the three proxy variables above, or the server stops |
| `UPHEAP_PROXY_AUTH_CLI_ID_TOKEN_HEADER` | `X-CLI-ID-TOKEN` | The request header the command-line client sends its ID token in. Can't be `Authorization`, `Cookie` or `UPHEAP_PROXY_AUTH_HEADER`'s header, or the server stops. Needs `UPHEAP_PROXY_AUTH_CLI_CLIENT_ID`, or the server stops |
| `UPHEAP_PROXY_AUTH_CLI_ACCESS_TOKEN_HEADER` | `X-CLI-ACCESS-TOKEN` | The request header the command-line client sends its access token in, for a proxy that wants one. The server never reads it; it only tells the client the name. Blank, the client sends none. Needs `UPHEAP_PROXY_AUTH_CLI_CLIENT_ID`, or the server stops |
| `UPHEAP_PROXY_AUTH_CLI_SCOPES` | `openid email profile offline_access` | The scopes the command-line client asks the provider for, separated by spaces. Needs `UPHEAP_PROXY_AUTH_CLI_CLIENT_ID`, or the server stops |
| `UPHEAP_SCIM_TOKEN` | none | The bearer token the provider's SCIM client sends, at least 32 characters; make one with `openssl rand -hex 32`. Needs the provider or the sign-on proxy. Unset, there are no SCIM endpoints. See [Provisioning over SCIM](sign-in.md#provisioning-over-scim) |
| `UPHEAP_TICK_TOKEN` | none | The bearer token a scheduler sends to `POST /internal/tick`, which runs the server's scheduled work; at least 32 characters, make one with `openssl rand -hex 32`. Unset, the endpoint doesn't exist. See [Scheduled work](operations.md#scheduled-work) |
| `UPHEAP_TICK_INTERVAL_SECS` | none | Whole seconds, at least 1. Set, the server runs the scheduled work itself on that interval, for a server that isn't paused between requests. Unset, only a call to the endpoint runs it |
| `UPHEAP_JIRA_SITE` | none | The Jira Cloud address, `https://example.atlassian.net`; must be `https://`, with no path, query or name and password. Set it with the next three, or none of the four. Needs `UPHEAP_TICK_TOKEN` or `UPHEAP_TICK_INTERVAL_SECS`, or the server stops: nothing would check the account |
| `UPHEAP_JIRA_EMAIL` | none | The email of the Jira account the server signs in as |
| `UPHEAP_JIRA_API_TOKEN` | none | An API token of that account, made at id.atlassian.com. The tick checks that Jira accepts it: a good token again every 10 minutes, a refused one on every tick, so a fixed token shows within a minute. `upheap jira status` shows the result |
| `UPHEAP_JIRA_OWNER` | none | The email of the person Jira work is done for. Only this person, when an admin of the heap, can link it to an epic; the mirror writes in Jira with the account above. Make that account before you turn the sync on when registration is open: whoever registers with this address first is the owner |
| `UPHEAP_OPERATOR_CONTACT` | none | One line of plain text, at most 200 characters, shown on the sign-in, reset and team pages wherever they say to ask whoever runs the server, and in the mail that tells the old address it was changed: who that is and how to reach them, such as `Ask Sam in #it`. Public: anyone who opens the sign-in page sees it |

## Serving HTTPS

Set `TLS_CERT_FILE` and `TLS_KEY_FILE` when the server has to speak TLS itself: a proxy that refuses to forward to a
plain HTTP backend, or a platform that mounts a certificate and key into each instance. Without them the server
speaks plain HTTP, and TLS ends at a proxy or at Cloud Run as usual.

- The files are read at startup. If one is missing, isn't PEM, or the key doesn't match the certificate, the server
  stops and names both paths.
- Replaced files are picked up within a minute, without a restart. A pair that fails to load is logged as a warning
  with both paths, every minute while it stays broken, and the old pair keeps serving.
- `/healthz` and `/readyz` are on the same listener, so probes must use HTTPS.
- `BASE_URL` stays the public URL people open, which is not always this address.
