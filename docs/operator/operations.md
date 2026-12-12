# Operations

Running Upheap in production: Google Cloud Run in front of a Neon Postgres database. Both scale to zero, so a
deployment with little use costs close to nothing. Why this pair, rather than a machine with a disk, is in
[decisions.md](../dev/decisions.md#20-production-runs-on-cloud-run-with-neon-postgres). How the server itself is configured
and deployed in general is in [architecture.md](../dev/architecture.md#configuration-and-deployment). Last reviewed
2026-11-11.

## Production setup

Set up by hand on 2026-11-08:

| Piece | Value |
| --- | --- |
| Google Cloud project | `upheap`, region `us-west1` (Oregon) |
| Neon | Postgres 17 in AWS `us-west-2` (Oregon), so queries stay in one region |
| Image repository | Artifact Registry `us-west1-docker.pkg.dev/upheap/upheap`, image `upheap-server`, tagged with the commit |
| Image cleanup | Keeps the 10 most recent images and deletes the rest once they're 2 days old; set 2026-11-11 |
| Cloud Run service | `upheap`, public, 1 CPU and 512 MiB, 80 requests per instance, at most 3 instances, startup probe on `/readyz`, startup CPU boost |
| Configuration | `DATABASE_URL` from the Secret Manager secret `upheap-database-url` (Neon's pooled URL, `sslmode=require`), `BASE_URL=https://upheap.barbashov.dev`, `DATABASE_MAX_CONNECTIONS=3`, `ALLOW_REGISTRATION=false`, and mail ([below](#mail)) |
| Mail | Resend, sending from the domain `mail.barbashov.dev`: `MAIL_URL` from the secret `upheap-mail-url`, `MAIL_FROM=Upheap <upheap@mail.barbashov.dev>`; set up 2026-12-12 |
| Domain | `upheap.barbashov.dev`, a Cloud Run domain mapping; DNS has a `CNAME` from `upheap` to `ghs.googlehosted.com` |
| Runtime identity | The service account `upheap-run`, whose only role is `secretmanager.secretAccessor` on the two secrets; it has none on the project |

Every deploy pushes an image, so without cleanup the repository grows with each merge, and Artifact Registry's free
tier holds 0.5 GB. The cleanup is tight because this is still a test deployment: the 10 newest images bound how
far back a rollback can go. Once real data goes in, loosen it, for example to keep 10 and delete after 30 days.
Google applies the policy in the background, about once a day.

Cloud Run terminates TLS for the mapped domain, with a certificate Google manages, so there is no reverse proxy. The
service's own `run.app` address still answers, but `BASE_URL` is the mapped domain, because it is the address people
open and the one links in mail and reset links point to. Each instance
keeps a small pool through Neon's pooled endpoint (PgBouncer), because several instances may run at once. The
startup probe uses `/readyz`, so no traffic reaches an instance before its migrations finish. Cold starts take about
a second, mostly Neon waking; `--min-instances=1` removes them for about $5–10 a month if they turn out to bother
people.

### Scheduled work

The server's scheduled work, such as checking the Jira account, runs when `POST /internal/tick` is called. Cloud Run has
no background timers, so Cloud Scheduler calls it every minute. Each job decides itself whether it is due, so the
schedule sets how soon a fixed problem shows, how soon changes reach Jira and how soon new Jira comments come back. The
tick needs `UPHEAP_TICK_TOKEN`, and Jira needs its four
settings ([configuration.md](configuration.md)); both tokens are secrets. One time:

```sh
openssl rand -hex 32 | gcloud secrets create upheap-tick-token --data-file=-
printf '%s' "<the Jira API token>" | gcloud secrets create upheap-jira-token --data-file=-
for SECRET in upheap-tick-token upheap-jira-token; do
  gcloud secrets add-iam-policy-binding $SECRET \
    --member=serviceAccount:$RUN_SA --role=roles/secretmanager.secretAccessor
done
gcloud run services update upheap --region=us-west1 \
  --update-secrets=UPHEAP_TICK_TOKEN=upheap-tick-token:latest,UPHEAP_JIRA_API_TOKEN=upheap-jira-token:latest \
  --update-env-vars=UPHEAP_JIRA_SITE=https://example.atlassian.net,UPHEAP_JIRA_EMAIL=bot@example.com,UPHEAP_JIRA_OWNER=owner@example.com

# The scheduler's own call. The token is in the job's header; to keep it out of the shell history, read it
# from the secret as below.
gcloud scheduler jobs create http upheap-tick --location=us-west1 --schedule="* * * * *" \
  --uri=https://upheap.barbashov.dev/internal/tick --http-method=POST \
  --headers="Authorization=Bearer $(gcloud secrets versions access latest --secret=upheap-tick-token)"
```

After a rotation of the tick token, update the scheduler job with `gcloud scheduler jobs update http upheap-tick`.
`upheap jira status` shows whether the last check passed. A call that answers `401` has the wrong token, and `404`
means the service has no `UPHEAP_TICK_TOKEN`.

## Deploying

[`.github/workflows/deploy.yml`](../../.github/workflows/deploy.yml) deploys `main` after CI passes on it. CI runs on
`main` after every merge as well as on pull requests, because a pull request may merge without being rebased onto
the latest `main`. Every check CI runs, Postgres among them, is required on `main`. The deploy can also be run by
hand from the Actions tab, without waiting for CI.

It builds the Docker image on the GitHub runner, pushes it to Artifact Registry, and runs `gcloud run deploy` with
every setting in the table above, so a manual change to one of them is undone on the next deploy: change the
workflow instead. Settings the workflow doesn't list keep their value on the service, and so does the public
(`allUsers`) binding, which isn't part of a revision. Environment variables and secrets are added to the service's
set rather than replacing it, so one set by hand, such as a sign-in provider's settings, survives a
deploy. A secret one belongs in Secret Manager, readable by `upheap-run`, and goes on the service with
`gcloud run services update upheap --region=us-west1 --update-secrets=NAME=secret:latest`. Taking one off is
`--remove-env-vars` or `--remove-secrets` on the same command; dropping it from the workflow doesn't.

The service runs as its own service account, `upheap-run`, rather than the project's default compute account, so
code running in the server, or anything that reaches the metadata server through it, gets a token that can read the
database URL and mail URL secrets and nothing else in the project. A new secret the service reads needs its own
binding for `upheap-run`; a deploy that names a secret `upheap-run` can't read fails.

The workflow signs in through Workload Identity Federation, not a service-account key in a repository secret:
GitHub's OIDC token is exchanged for the `github-deploy` service account, so there is no key to leak or rotate. Only `deploy.yml`, run from `main`
of this repository, can sign in; the repository is matched by its numeric id, which a renamed or recreated
repository wouldn't share. The deploy's actions are pinned to commits, like every workflow's, and its image is built
with no cache ([Pinned inputs and advisories](#pinned-inputs-and-advisories)).

### One-time setup

```sh
PROJECT_ID=upheap
PROJECT_NUMBER=$(gcloud projects describe $PROJECT_ID --format='value(projectNumber)')
DEPLOY_SA=github-deploy@$PROJECT_ID.iam.gserviceaccount.com
RUN_SA=upheap-run@$PROJECT_ID.iam.gserviceaccount.com
REPO=bzzzzzz/upheap
REPO_ID=$(gh api repos/$REPO --jq .id)

gcloud services enable iamcredentials.googleapis.com sts.googleapis.com
gcloud iam service-accounts create github-deploy --display-name="GitHub deploy"
# Deploys this one service only.
gcloud run services add-iam-policy-binding upheap --region=us-west1 \
  --member=serviceAccount:$DEPLOY_SA --role=roles/run.developer
gcloud artifacts repositories add-iam-policy-binding upheap --location=us-west1 \
  --member=serviceAccount:$DEPLOY_SA --role=roles/artifactregistry.writer
# Image cleanup. Dry run is a setting saved on the repository, and leaving the flag out keeps the old value, so
# --no-dry-run is needed for deletion to happen.
cat > /tmp/cleanup.json <<'EOF'
[
  {"name": "keep-recent", "action": {"type": "Keep"}, "mostRecentVersions": {"keepCount": 10}},
  {"name": "delete-old", "action": {"type": "Delete"}, "condition": {"olderThan": "2d"}}
]
EOF
gcloud artifacts repositories set-cleanup-policies upheap --location=us-west1 --policy=/tmp/cleanup.json --no-dry-run
# The runtime identity: reads the database URL (and the mail URL, see Mail) and nothing else. The deploy may start
# revisions that run as it, and as no other account.
gcloud iam service-accounts create upheap-run --display-name="Upheap server runtime"
gcloud secrets add-iam-policy-binding upheap-database-url \
  --member=serviceAccount:$RUN_SA --role=roles/secretmanager.secretAccessor
gcloud iam service-accounts add-iam-policy-binding $RUN_SA \
  --member=serviceAccount:$DEPLOY_SA --role=roles/iam.serviceAccountUser

gcloud iam workload-identity-pools create github --location=global --display-name=GitHub
gcloud iam workload-identity-pools providers create-oidc upheap --location=global \
  --workload-identity-pool=github --issuer-uri=https://token.actions.githubusercontent.com \
  --attribute-mapping=google.subject=assertion.sub,attribute.repository_id=assertion.repository_id \
  --attribute-condition="assertion.repository_id=='$REPO_ID' && assertion.ref=='refs/heads/main' && assertion.workflow_ref=='$REPO/.github/workflows/deploy.yml@refs/heads/main'"
gcloud iam service-accounts add-iam-policy-binding $DEPLOY_SA --role=roles/iam.workloadIdentityUser \
  --member=principalSet://iam.googleapis.com/projects/$PROJECT_NUMBER/locations/global/workloadIdentityPools/github/attribute.repository_id/$REPO_ID

# The domain. Its DNS needs the CNAME the mapping lists (`gcloud beta run domain-mappings describe`).
gcloud beta run domain-mappings create --service=upheap --domain=upheap.barbashov.dev --region=us-west1

gh variable set GCP_PROJECT_ID --body $PROJECT_ID
gh variable set GCP_REGION --body us-west1
gh variable set GCP_DEPLOY_SERVICE_ACCOUNT --body $DEPLOY_SA
gh variable set GCP_WORKLOAD_IDENTITY_PROVIDER \
  --body projects/$PROJECT_NUMBER/locations/global/workloadIdentityPools/github/providers/upheap
# The address people open. Production maps a domain to the service; without one, use the service's run.app URL.
gh variable set BASE_URL --body https://upheap.barbashov.dev
```

## Mail

Production sends mail through Resend over SMTP ([mail.md](mail.md)). The sending domain, `mail.barbashov.dev`, is
verified in Resend with the SPF, DKIM and MX records it lists, and the API key has sending access only. The deploy
workflow sets `MAIL_URL` from the secret and `MAIL_FROM` itself, so change them there, not on the service. One time,
with the key from Resend:

```sh
printf '%s' 'smtps://resend:<API key>@smtp.resend.com:465' | gcloud secrets create upheap-mail-url --data-file=-
gcloud secrets add-iam-policy-binding upheap-mail-url \
  --member=serviceAccount:$RUN_SA --role=roles/secretmanager.secretAccessor
```

To rotate the key, add a new version (`gcloud secrets versions add upheap-mail-url --data-file=-`) and deploy: the
service reads `latest` when a revision starts. To check mail, run the image locally as in the next section. The
command reads the server's settings but opens no database, so `DATABASE_URL` only has to be well formed:

```sh
docker run --rm -e MAIL_URL="$(gcloud secrets versions access latest --secret=upheap-mail-url)" \
  -e MAIL_FROM='Upheap <upheap@mail.barbashov.dev>' \
  -e DATABASE_URL=sqlite://unused.db -e BASE_URL=https://upheap.barbashov.dev \
  us-west1-docker.pkg.dev/upheap/upheap/upheap-server:<commit> mail test you@example.com
```

## Resetting a password

Production has mail set up, so users ask for a reset link on the sign-in page. When mail doesn't arrive, a user who
forgot their password needs a reset link from whoever runs the server
([accounts.md](accounts.md#resetting-a-password)). Cloud Run has no shell, so run the image locally with the two
variables the command needs, the secret's value and the production address:

```sh
docker run --rm -e DATABASE_URL="$(gcloud secrets versions access latest --secret=upheap-database-url)" \
  -e BASE_URL=https://upheap.barbashov.dev \
  us-west1-docker.pkg.dev/upheap/upheap/upheap-server:<commit> user reset-link <username or email>
```

It prints the link on stdout; give it to the person yourself. `BASE_URL` has to be the address people open, or the
link points elsewhere.

## Removing unused document images

An item keeps every image uploaded to it, whether a version of one of its documents names it or not. The limits
([configuration.md](configuration.md)) stop an item growing without end, but an item at its limit takes no new images
and the unnamed ones keep their bytes in the database. The command lists the images no version of their item names, and
with `--apply` deletes them. It takes the same environment variables as the server (at least `DATABASE_URL` and
`BASE_URL`), so on Cloud Run run the image locally as above:

```sh
upheap-server document remove-unused-images            # lists them, changes nothing
upheap-server document remove-unused-images --apply    # deletes them
```

An image counts as unused when `image:<sha256>` is in the source of no version of any document of its item. Every
version counts, old ones too, and a version of another item doesn't. The match is plain text, so an image named only
in a code block stays. An image uploaded less than 24 hours ago is never removed, since an upload comes before the
version that names it; uploading an image the item already has counts as uploading it then, so the 24 hours start
again. No flag changes that. It runs beside a server of the same version, runs no migrations and starts no server. It takes each heap's lock while it reads an item, as uploads and publishes do, so a version
published meanwhile is seen.

It prints a line for each image, `<team slug>/<heap slug>/<item key> <sha256> <bytes>`, then a summary: `Would remove 3
images (1234567 bytes) from 2 items. Run again with --apply to remove them.`, or with `--apply` `Removed 3 images
(1234567 bytes) from 2 items.`, or `No unused images older than 24 hours.` Nothing is written to the item's History. If
it fails halfway, what it already removed stays removed and the lines already printed show which. Exit codes: `0` done
or nothing to remove, `1` anything else, a database a version behind included, `2` wrong arguments, `5` the database
can't be reached.

Someone who uploads an image and publishes a version naming it more than 24 hours later may find the command ran in
between and removed it. The publish is then refused (`missing_image`, naming the address) and nothing is written;
uploading the same bytes again gives the same address, and the publish goes through. A version published before
publishing checked its images may still name one that is gone and show it broken; uploading the same bytes again
fixes every version that names it.

## Request logs hold sign-in links

Reset, confirmation, email-change and invite links carry their token in the URL's path, and so do the API calls the
web app makes for them. Upheap's own log records the route with `{token}` in place of the token, but whatever sits
in front of it (Cloud Run, nginx, a load balancer) logs the whole path. Anyone who can read those logs can use a link
that is still valid: an unused reset link is the account, an invite link is a way into the team until it expires.
The pages send `Referrer-Policy: no-referrer`, so the requests they make carry no `Referer` with the token.

The paths, each followed by the token:

| Pages | API |
| --- | --- |
| `/reset/` | `/api/v1/password-resets/` |
| `/confirm/` | `/api/v1/email-confirmations/` |
| `/change-email/` | `/api/v1/email-changes/` |
| `/invite/` | `/api/v1/invites/` (and `.../join`, `.../register` after the token) |

So treat the proxy's request log as holding credentials:

- **Limit who can read it** to the people who could make these links anyway: whoever runs the server.
- **Keep the token out of it where the proxy can.** Mask it in the path, or leave these requests out. With nginx,
  log a masked copy:

  ```nginx
  map $request_uri $masked_uri {
      "~^(?<head>/(reset|confirm|change-email|invite)/|/api/v1/(password-resets|email-confirmations|email-changes|invites)/)[^/?]+(?<tail>.*)$" "${head}TOKEN${tail}";
      default $request_uri;
  }
  log_format masked '$remote_addr - $remote_user [$time_local] "$request_method $masked_uri $server_protocol" '
                    '$status $body_bytes_sent "$http_referer" "$http_user_agent"';
  access_log /var/log/nginx/upheap.log masked;
  ```

A link stays valid only until it is used or expires, so an old log holds less than a new one, but an unused invite
link stays good for days. Moving the token out of the path, into the URL's fragment for the pages
(`/reset#<token>`) and the request body for the API calls, would keep it out of every log. It changes the format of
links already mailed and pasted around, so Upheap doesn't do it yet.

### In production

Checked 2026-12-08. Cloud Run writes every request, path and `Referer` included, to the log
`run.googleapis.com/requests` in the project's `_Default` log bucket, kept 30 days and copied nowhere else (the
project has only the `_Default` and `_Required` sinks). Cloud Run can't mask a field. Reading the log takes
`logging.logEntries.list` on the project, and only the owner has it, through `roles/owner` on the project and
organization admin above it. The project's other bindings are Google's service agents, which act only for their own
service.

Nobody else has a role on the project or the organization, and the log bucket's views have no grants of their own.
The runtime identity, `upheap-run`, has no role on the project, so code running in the service can't read the log,
and neither can a change merged to `main` that starts a revision as it. Until 2026-12-08 the default compute account
and the Cloud Build service account both had `roles/cloudbuild.builds.builder`, which can read it. Nothing uses
Cloud Build, so both roles were removed. A build would now need a service account given its own roles.

To leave these requests out of the log altogether, exclude them from the `_Default` sink:

```sh
gcloud logging sinks update _Default --add-exclusion=name=sign-in-links,filter='log_id("run.googleapis.com/requests") AND (httpRequest.requestUrl=~"/(reset|confirm|change-email|invite)/|/api/v1/(password-resets|email-confirmations|email-changes|invites)/" OR httpRequest.referer=~"/(reset|confirm|change-email|invite)/")'
```

That isn't done: only the owner can read the log, and those requests help when a link doesn't work. Re-check the
list after any change to the project's IAM: `gcloud projects get-iam-policy upheap` and `gcloud logging sinks list`.

## Rolling back

Send traffic to an earlier revision:

```sh
gcloud run services update-traffic upheap --region us-west1 --to-revisions=<revision>=100
```

Only revisions whose image is still in the repository can start, so a rollback reaches back at most 10 deploys
(see the image cleanup under [Production setup](#production-setup)).

## Releasing the CLI and the server

[`.github/workflows/release.yml`](../../.github/workflows/release.yml) builds the `upheap` CLI and the `upheap-server`
binary (web app embedded) for Apple silicon macOS and x86_64 and aarch64 Linux when a `vX.Y.Z` tag is pushed,
publishes the six archives and `SHA256SUMS` as a GitHub Release, and updates the cask in `bzzzzzz/homebrew-tap`, which
installs only the CLI. Each archive gets a build provenance attestation, and the repository's immutable releases
setting makes GitHub refuse any change to a published release's assets; the run checks both before it touches the
tap. Why it is built this way is in
[decisions.md](../dev/decisions.md#30-the-cli-ships-as-a-homebrew-cask-from-its-own-tap-built-by-a-hand-written-workflow).

To cut a release:

1. Bump `version` in `[workspace.package]` of `Cargo.toml` in a pull request (`cargo update -w` refreshes
   `Cargo.lock`), and merge it.
2. Tag the commit on main: `git fetch origin && git tag vX.Y.Z origin/main && git push origin vX.Y.Z`.
3. Approve the Homebrew tap job when the run asks for it: once the release is published, the run waits for the
   owner's review before it gets the tap's key (see [Secrets in GitHub Actions](#secrets-in-github-actions)).

The workflow refuses a tag that doesn't match that version or isn't on main, and never replaces a published release;
its steps' error messages say what else it checks and what to do. Pull requests that touch the packaging or what the
CLI is built from run it as a dry run that publishes nothing.

Recovering from a failed run:

- **The tap job** (a bad key, the network): re-run the failed jobs. It leaves the tap alone if the cask is unchanged.
- **A build or release failure before the release exists:** re-run the failed jobs if the cause has passed (the
  network, a runner). If the tagged commit is what's wrong, the tag is spent, because nobody can move or delete a
  `v*` tag: fix it on main, bump to the next patch version and tag that.
- **A tag that should never have existed** (a typo, a version main isn't at yet, a commit that isn't on main): it
  publishes nothing. When it is in the way of the tag you meant, the owner turns the ruleset "Release tags: never
  moved or deleted" off in the repository's settings, deletes the tag (`git push origin :refs/tags/vX.Y.Z`), and
  turns the ruleset back on.
- **A bad published release:** publish a new patch version. GitHub refuses to replace its assets.
- **"Release vX.Y.Z was published but isn't immutable":** immutable releases were off when it was published, and a
  release doesn't become immutable later. Turn the setting on (one-time setup below), then bump to the next patch
  version and tag that. The cask stays on the previous version until then.

### One-time setup

Immutable releases, the tap repository, the `release` environment, a deploy key that can write to the tap, and the
environment's secret that holds the key. `OWNER_ID` is the owner's numeric user ID (`gh api user --jq .id`):

```sh
gh api -X PUT repos/bzzzzzz/upheap/immutable-releases
gh repo create bzzzzzz/homebrew-tap --public --add-readme --description "Homebrew tap for Upheap"
gh api -X PUT repos/bzzzzzz/upheap/environments/release --input - <<EOF
{"reviewers": [{"type": "User", "id": $OWNER_ID}], "prevent_self_review": false,
 "deployment_branch_policy": {"protected_branches": false, "custom_branch_policies": true}}
EOF
gh api -X POST repos/bzzzzzz/upheap/environments/release/deployment-branch-policies -f name='v*' -f type=tag
TMP=$(mktemp -d)
ssh-keygen -t ed25519 -N '' -C upheap-release -f $TMP/key
gh repo deploy-key add $TMP/key.pub --repo bzzzzzz/homebrew-tap --allow-write --title upheap-release
gh secret set HOMEBREW_TAP_DEPLOY_KEY --repo bzzzzzz/upheap --env release < $TMP/key
rm -rf $TMP
```

To rotate the key, run the last five lines with a new title, then delete the old key
(`gh repo deploy-key list --repo bzzzzzz/homebrew-tap`, then `gh repo deploy-key delete <id> --repo bzzzzzz/homebrew-tap`).

## Secrets in GitHub Actions

A branch pushed to this repository runs its own copy of the workflow files, so a secret stored on the repository can
be read from any pushed branch, with nothing merged: add a workflow that prints it. Branch protection doesn't help,
since it covers only `main`. So the repository holds no secrets of its own. Each one lives in an environment, which
gives it only to a job that names the environment, and only on a ref the environment admits:

| Environment | Secret | Admits | Used by |
| --- | --- | --- | --- |
| `release` | `HOMEBREW_TAP_DEPLOY_KEY`, the key that can push to the tap | Tags `v*`, once the owner approves the job | The tap job of `release.yml` |
| `auto-merge` | `AUTO_MERGE_TOKEN`, a fine-grained personal access token for this repository (Contents and Pull requests: read and write) | The branch `main` | `auto-merge.yml` |

The deploy to Cloud Run needs neither: its identity is bound to `deploy.yml` on `main`
([One-time setup](#one-time-setup)).

The tap's key matters most. A cask is Ruby that runs on every Mac at the next `brew upgrade`, so whoever holds the
key runs code on every CLI user's machine. Two rulesets keep a `v*` tag from being a way around the environment:
"Release tags: only the owner creates them" lets only a repository admin create one, and "Release tags: never moved
or deleted" lets nobody, the owner included, move or delete one. The owner's approval of the tap job is the last
check: read which tag and commit the run is for before approving.

`auto-merge.yml` runs on `pull_request_target`, so its definition never comes from the pull request, and the
environment refuses a run whose base branch isn't `main`. GitHub blocks that trigger on a public repository unless
an Actions policy allows it, so the policy "Auto-merge may run on pull_request_target" allows it for that one
workflow file. Without the policy every run of the workflow ends in a startup failure with no jobs, and pull
requests wait to be merged by hand.

CI fails a workflow that uses a secret in a job with no environment (`scripts/check-workflow-secrets.py`). That
catches a mistake; what enforces the rule is that the repository has no secrets to read. So a new secret goes into
an environment, never onto the repository: `gh secret list --repo bzzzzzz/upheap` prints nothing.

Setting up the `auto-merge` environment, the policy and the rulesets:

```sh
gh api -X PUT repos/bzzzzzz/upheap/environments/auto-merge --input - <<'EOF'
{"deployment_branch_policy": {"protected_branches": false, "custom_branch_policies": true}}
EOF
gh api -X POST repos/bzzzzzz/upheap/environments/auto-merge/deployment-branch-policies -f name=main -f type=branch
gh secret set AUTO_MERGE_TOKEN --repo bzzzzzz/upheap --env auto-merge   # paste the token
gh api -X POST -H "X-GitHub-Api-Version: 2026-03-10" repos/bzzzzzz/upheap/actions/policies --input - <<'EOF'
{"name": "Auto-merge may run on pull_request_target", "enforcement": "active",
 "conditions": {"workflow_path": {"include": [".github/workflows/auto-merge.yml"], "exclude": []}},
 "rules": [{"type": "restrict_action_events", "parameters": {"allowed_events": ["pull_request_target"]}}]}
EOF

# Actor 5 is the repository's admin role.
gh api -X POST repos/bzzzzzz/upheap/rulesets --input - <<'EOF'
{"name": "Release tags: only the owner creates them", "target": "tag", "enforcement": "active",
 "conditions": {"ref_name": {"include": ["refs/tags/v*"], "exclude": []}},
 "bypass_actors": [{"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}],
 "rules": [{"type": "creation"}]}
EOF
gh api -X POST repos/bzzzzzz/upheap/rulesets --input - <<'EOF'
{"name": "Release tags: never moved or deleted", "target": "tag", "enforcement": "active",
 "conditions": {"ref_name": {"include": ["refs/tags/v*"], "exclude": []}}, "bypass_actors": [],
 "rules": [{"type": "update"}, {"type": "deletion"}, {"type": "non_fast_forward"}]}
EOF
```

## Pinned inputs and advisories

What the workflows and the image are built from is pinned, so a moved tag upstream can't change it: every action to a
commit, and every image in the Dockerfile to a digest. Once the setting below is on, the repository refuses a workflow
that uses an action by tag or branch ("require actions to be pinned to a full-length commit SHA"). Dependabot proposes the updates once a week
(`.github/dependabot.yml`), and its pull requests are merged by hand.

Any job that runs on `main` can write the Actions cache, so the deploy builds its image with no cache, and the
release builds use none either: nothing CI's actions or tests could write reaches what ships.

Advisories reach the owner two ways. Dependabot alerts and security updates watch GitHub's advisory database and open
a pull request for each fix. The Advisories workflow (`.github/workflows/advisories.yml`) runs `cargo deny check
advisories sources` and `npm audit --omit=dev --audit-level=moderate` every day, and its failure mail is the alert;
`deny.toml` lists the advisories it ignores and why. It runs by hand from the Actions tab too.

Turning on the pinning rule, Dependabot alerts and security updates:

```sh
gh api -X PUT repos/bzzzzzz/upheap/actions/permissions -F enabled=true -f allowed_actions=all -F sha_pinning_required=true
gh api -X PUT repos/bzzzzzz/upheap/vulnerability-alerts
gh api -X PUT repos/bzzzzzz/upheap/automated-security-fixes
```

## Cautions

- **The macOS binary isn't notarized**
  ([decisions.md](../dev/decisions.md#30-the-cli-ships-as-a-homebrew-cask-from-its-own-tap-built-by-a-hand-written-workflow)):
  Gatekeeper is handled by the cask. The keychain doesn't ask after an upgrade, since the entry is read through
  the system's `security` tool ([architecture.md](../dev/architecture.md#cli)). A sign-in made by a
  version before that asks for `security` until the entry is next written, at the next refresh or sign-in, which
  makes it `security`'s; "Always Allow" ends it at once. A cask's
  `zap` doesn't remove keychain entries; `upheap auth logout` does.
- **sqlx through the pooler.** sqlx prepares statements and sets `extra_float_digits` when it connects, either of
  which PgBouncer can refuse. Neon's pooler accepted both on the first deploy. If a later Neon change breaks it, put
  the direct endpoint in the secret, or have `store::connect` stop sending the parameter
  (`PgConnectOptions::extra_float_digits(None)`; no column is a float).
- **Several instances start at once.** Migrations run under a transaction-scoped advisory lock, so each is applied
  once ([architecture.md](../dev/architecture.md#configuration-and-deployment)). Each scheduled job is leased in the
  database, so ticks on several instances run it once ([Scheduled work](#scheduled-work)).
- **No work between requests.** Cloud Run pauses the CPU between requests, so a timer in the server doesn't run
  there. Scheduled work runs from the tick, which Cloud Scheduler calls every minute
  ([Scheduled work](#scheduled-work)); without that job, none of it runs.
- **Neon plan limits.** The free tier has about 0.5 GB of storage and a short restore window. Decide whether a paid
  plan is needed, and check the restore window, before real data goes in.
