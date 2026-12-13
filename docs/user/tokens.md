# Machines without a browser

Signing the CLI in with a personal token, where there is no browser to sign in with or no keychain to keep the
sign-in.

A cloud session, a container or CI has no browser to sign in with and often no keychain. Make a token for it on the
web app's Account page, under Command line: **Make a token**, pick how long it lasts, and copy it, since it is shown
once. Then give the machine the server, the token and the heap to work in, since it has no config file with a
default heap:

```sh
UPHEAP_SERVER=https://upheap.example.com UPHEAP_TOKEN=uph_... UPHEAP_HEAP=sam/personal \
  upheap item add "Rotate the staging certs"
```

The token goes only to the server `UPHEAP_SERVER` (or the config file) names. A `--server` naming any other server
is refused with exit 2 before a request is made, `auth login` included, so a command can't hand the token to a server it doesn't belong to.
To use a token with another server, set `UPHEAP_SERVER` to it.

A token can do anything you can, until it expires or you revoke it on the same page. Changing or resetting your
password revokes all of them. When the server refuses the token, the command exits 6 and says whether it was
revoked, has expired or isn't one the server knows.

If you sign in through your organisation's provider, a token lasts 30 days, 90 days or a year ("never" isn't
offered), so it can't outlive your removal there. A never-expiring token you made earlier was given an end a year
after the server next started.
