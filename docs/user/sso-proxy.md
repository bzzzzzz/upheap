# Behind a sign-on proxy

Signing the CLI in on a server that sits behind a single sign-on proxy, which refuses every request that doesn't carry
the identity provider's tokens.

## When it applies

The proxy stands in front of the server and sends you to the company's sign-in page when you open it in a browser.
Upheap's own sign-in can't pass it: its tokens are not the provider's. So the CLI signs in at the identity provider
itself, and sends the provider's tokens with every request, in the headers the proxy expects. Ask whoever runs the
server whether it is set up this way; if it is, the steps are the same as for any server.

## Sign in

```sh
upheap auth login --server https://upheap.example.com
```

The CLI asks the server how to sign in, opens the provider's sign-in page in the browser, and waits for it to come
back to a port on your machine. You sign in as you do for any other app of the company. It then keeps the provider's
tokens in the keychain, and the server's settings in `config.toml`, in a `servers` table of its own
([reference.md](reference.md)).

Before the first sign-in the CLI prints the identity provider and client ID the server named, so you can check that
it is where you expect to sign in: if it isn't, stop with Ctrl-C. If the server later names another provider than the
one you signed in at, login is refused (exit 3). If you expect the change, sign out and in again: `upheap auth logout`
(with `--local` if the old provider is gone), then `upheap auth login`. The provider's endpoints must be https, or on
this machine.

The first time you use the server, you also need an account on it: open the server in a browser once, pick a username,
and run `upheap auth login` again. Until you do, login stops with that hint and keeps no tokens, and leaves the
config file and any earlier sign-in as they were.

If the proxy keeps the CLI from reading the server's settings, login uses the ones saved in `config.toml` by an earlier
sign-in, with the flags below on top. With none saved it tries the server's own sign-in, and when the proxy blocks that too
it says so and asks for them. Whoever runs the server has them:

```sh
upheap auth login --server https://upheap.example.com \
  --issuer https://sso.example.com/realms/acme --client-id upheap-cli
```

`--id-token-header`, `--access-token-header` and `--scopes` give the headers the proxy wants the tokens in and what to
ask the provider for, when they aren't the defaults. They also override what the server publishes. `upheap auth login
--help` lists them.

### Without a browser

```sh
upheap auth login --device --server https://upheap.example.com
```

On a machine with no browser, such as one you reach over SSH, the CLI prints a page and a code instead. Open the page on
any device, enter the code and sign in there; the CLI waits until you have, or until the code expires, and then
signs in as above. The identity provider has to allow the device flow for the CLI's client: if it doesn't, the CLI
says so, and you sign in without `--device` on a machine with a browser.

## With a client certificate

Some proxies refuse any connection that doesn't present a certificate from your machine (mutual TLS). Behind one, the
CLI can't reach the server at all until you give it yours: a certificate and its private key, as PEM files, with the
key not encrypted.

```sh
upheap auth login --server https://upheap.example.com \
  --client-cert ~/certs/laptop.pem --client-key ~/certs/laptop.key
```

Every request to the server then presents the certificate, from the first one of the login. If the identity provider
wants it too, add `--client-cert-for-provider`. The login keeps the files' absolute paths in `config.toml`, not their
contents, and reads them again whenever they change: keep them where they are, or replace them in place when they
expire. A file that has moved or can't be read stops every command with an error naming it (exit 6); log in again with
the new paths, or log out to drop them (with `--local` if the provider gets the certificate too). A later
`upheap auth login` without the flags keeps the saved certificate.

A proxy that refuses the certificate, or gets none, either drops the connection, which shows as "can't reach the
server" (exit 5) with the TLS error under it, or answers with an error page of its own, such as a `400`, depending on
the proxy.

## Day to day

Every command works as it does elsewhere. The provider's tokens last about an hour, and the CLI refreshes them at the
provider before they run out, so you aren't sent to the browser again until the provider ends your session.

When the provider refuses a refresh, or the proxy sends the CLI to its sign-in page, the command exits 4 with `not
signed in`: run `upheap auth login` again. When the provider can't be reached, the command exits 5 and the sign-in is
kept for the next try. Each sign-in notes the hosts the provider's endpoints are on. When the provider later moves
its token endpoint to another host, the command exits 3 with a message that names it, and the sign-in is kept: sign in
again. Sign out still works, but doesn't send the refresh token to a new host: it forgets the sign-in here only, and
says so.

`UPHEAP_TOKEN` doesn't work behind such a proxy: a personal token is an Upheap token, which the proxy refuses. For
a machine without a browser, sign in with `--device`.

## Sign out

```sh
upheap auth logout
```

It revokes the refresh token at the provider, when the provider has a revocation endpoint, forgets the tokens and
removes the server's `servers` table. `--local` does the last two without asking the provider, for a provider that is
out of reach: the sign-in then stays open at the provider until its tokens expire, as it does when the provider has no
revocation endpoint, and the command says so.
