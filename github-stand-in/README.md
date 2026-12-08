# GitHub stand-in

The subset of GitHub's REST API that the git connector calls (spec
[`p3/15`](../specs/p3/15-git-connector.md) §7, C17), for the Phase 3 test stacks: no test reaches
github.com. One file, `server.mjs`, on Node 24 with no dependency, state in memory. From Phase 6 it
also serves the echo API that the API-call cases call (spec
[`p6/10`](../specs/p6/10-api-operations.md) C20).

- **API**: HTTPS on `HTTPS_PORT` (default `443`) for the host `github-stand-in`, with the committed
  test-only leaf certificate. Paths relative to `/repos/<owner>/<name>`, as spec §7 lists them.
- **Echo API**: the same listener and certificate, for the hosts `api.stand-in.test` and
  `api-private.stand-in.test` (chosen by the `Host` header, else the TLS server name; every other name is
  the GitHub API). See [The echo API](#the-echo-api-spec-p610-c20).
- **Admin API**: plain HTTP on `ADMIN_PORT` (default `8080`), for tests only (spec Annex A). The
  two listeners never serve each other's routes; the edge never routes either.
- Blob and tree ids are git's (SHA-1 over git's object encoding), so the connector's blob-id
  comparison is real. The tests compare them with `git` on the same files.
- Nothing that holds a token is logged, and the GitHub API never answers one (the echo API echoes
  headers by design). Request bodies above 64 MiB answer `413`.

## Run it

```bash
node server.mjs                               # as root, or:
HTTPS_PORT=8443 ADMIN_PORT=8080 node server.mjs
docker build -t kn-github-stand-in github-stand-in/
docker run --rm --sysctl net.ipv4.ip_unprivileged_port_start=0 -p 127.0.0.1:8027:8080 kn-github-stand-in
```

The image runs as the `node` user, so binding `443` needs
`--sysctl net.ipv4.ip_unprivileged_port_start=0` (compose: `sysctls:
{net.ipv4.ip_unprivileged_port_start: 0}`). A compose healthcheck can use busybox's `wget`:
`wget -qO- http://127.0.0.1:8080/_admin/health`. `smoke.sh [tag] [docker build flags]` builds the
image, runs it, waits for `/_admin/health`, checks one HTTPS call with
`curl --cacert certs/ca.test-only.pem --resolve github-stand-in:<port>:<address>` and stops it.

Tests (Node 22 or 24, `git` and `openssl` on the `PATH`):

```bash
cd github-stand-in && node --test 'test/*.test.mjs'
```

The `github-stand-in` workflow runs them and `smoke.sh` on every pull request that touches this
directory, and pushes `ghcr.io/kelta-io/kn-github-stand-in:<commit>` from `main` (the digest is in
the job summary). The test overlays pin that image by digest.

## The API

| Call | Answers |
|---|---|
| `GET ` (the repository) | `default_branch`, `visibility`, `private`, `full_name`, `permissions.{admin,maintain,push,triage,pull}`; `301` with the `redirect` knob |
| `GET /git/ref/heads/<branch>` | `ref`, `object.{sha,type}`; `404` |
| `GET /git/commits/<sha>` | `sha`, `tree.sha`, `parents[].sha`, `message`; `404` |
| `GET /git/trees/<sha>[?recursive=1]` | `sha`, `tree[].{path,mode,type,sha,size?}` (trees `040000`, recursive paths relative to that tree, pre-order), `truncated`; a commit's sha lists its tree; any `recursive` value recurses, as on GitHub |
| `POST /git/trees` | `base_tree`, `tree[]` of `{path, mode, type, content}`, `{…, sha}` or `{…, sha: null}` (delete); nested paths create or rewrite their trees, a tree that becomes empty disappears; `201 {sha, tree, truncated}`; `422` for a bad entry, an unknown `base_tree` or `sha`, a path through a file, or a delete of a path the base lacks |
| `POST /git/commits` | `message`, `tree`, `parents`; `201 {sha, tree.sha, parents[].sha}`; `422` for an unknown tree or parent |
| `POST /git/refs` | `ref` (`refs/heads/…` only), `sha`; `201`; `422` "Reference already exists" or for an unknown commit |
| `PATCH /git/refs/heads/<branch>` | `sha`, `force`; `200`; `422` "Update is not a fast forward" unless `force` is `true` or the head is an ancestor of `sha`; `422` for a missing ref |
| `DELETE /git/refs/heads/<branch>` | `204` (closes its open pull requests); `422` for a missing ref or the default branch. Not in §7: the conformance run cleans up with it |
| `GET /pulls?head=<owner>:<branch>&base=<base>&state=open` | array (newest first) of `number`, `state`, `title`, `head.ref`, `base.ref`, … |
| `POST /pulls` | `title`, `head` (`branch` or `owner:branch`), `base`, `body`; `201 {number, html_url, …}`; `422` for an open pull request with that head and base, an unknown head or base, or no commit between them |
| `PATCH /pulls/<number>` | `state` (`closed`, `open`), `title`, `body`; `200`; `404` |

A branch in a ref path arrives with `/` literal or as `%2F`; both are the same branch. A name git
refuses (`..`, an empty or dot-led part, `.lock`) is `404` on a read and `422` on a write: a path
never leaves its repository.

Models: tokens per repository (`Authorization: Bearer <t>` or `token <t>`). No token or an unknown
one is `401`; a token of another repository, or any token on a repository the stand-in does not
hold, is `404`; a token with `push: false` reads, gets `permissions.push: false`, and each write is
`403`. Unlike GitHub, a public repository is not readable with another repository's token: tokens
are per repository whatever the visibility. An empty repository (created with no files) answers its
`GET` with `default_branch`, and every `/git/…` call `409` "Git Repository is empty.". Normal
answers carry `x-ratelimit-limit`, `x-ratelimit-remaining` (always above 0) and `x-ratelimit-reset`.
Bodies are JSON with `Content-Type: application/json; charset=utf-8`; errors are `{message,
documentation_url}` (`422`s from `/pulls` add GitHub's `errors`).

Our belief, which the conformance run settles: a `sha: null` delete of a path the base tree lacks
answers `422`.

## The admin API (spec Annex A)

Plain HTTP, JSON in and out. Admin calls are never in `/_admin/requests`.

| Call | Does |
|---|---|
| `GET /_admin/health` | `200 {"ok":true}` (the compose healthcheck; spec Annex A gains this row) |
| `POST /_admin/repos` `{owner, name, defaultBranch?, visibility?, files, tokens: [{token, push}]}` | `201 {headCommit}`: one commit of `files` on the default branch (default `main`); no files is an empty repository, `headCommit: null`. `visibility` default `private`; `push` default `true`. `409` if it exists |
| `GET /_admin/repos/<o>/<n>/branches/<branch…>` | `200 {commit, parents, files}`, the head commit's whole file map (path → text); `404` |
| `POST /_admin/repos/<o>/<n>/commits` `{branch, files: {path: text \| null}, message?}` | `201 {commit}`: a commit by someone else on the branch head, the branch created from the default branch when absent (`null` removes a file) |
| `GET /_admin/repos/<o>/<n>/pulls` | `200`, a bare array `[{number, title, body, head, headCommit, base, state}]` (`head`, `base`: branch names; `headCommit` follows the branch while open) |
| `POST /_admin/repos/<o>/<n>/pulls/<number>/merge` `{deleteBranch?}` | `200 {commit}`: a merge commit on the base with parents `[baseHead, headCommit]` and the head's tree; closes the pull request; deletes the head branch when asked. `409` when not open |
| `PATCH /_admin/repos/<o>/<n>` `{latencyMs?, truncateTrees?, redirect?, rateLimited?, addTokens?}` | `200` with the knobs (below) |
| `GET /_admin/requests?repo=<owner>/<name>` | `200`, a bare array of every API call to that repository: `[{method, path, authorized, ref?, force?}]`. `path` as requested (query included), `authorized` whether the token was accepted for the repository, `ref` the `refs/heads/…` a ref write targets (decoded), `force` a ref update's flag. Never a token |
| `GET /_admin/echo/requests?tag=<tag>` | `200 {requests: [{method, path, query, headers, body}]}`: the echo API's requests that carried `X-Acc-Tag: <tag>`, oldest first (below); `400` without `tag` |
| `POST /_admin/reset` | `204`: forgets every repository, token and request, and the echo API's record and `failTimes` counts |

Knobs, per repository:

- `latencyMs` (0–600000): every API answer to the repository waits that long, `401`s included.
- `truncateTrees`: every `GET /git/trees/…` answers `truncated: true`.
- `redirect`: the repository's `GET` answers `301` with `Location: /repos/<owner>/<name>/_moved`,
  under the repository's prefix, so a followed redirect would appear in `/_admin/requests`.
- `rateLimited`: `primary` answers every call `403` with `x-ratelimit-remaining: 0` and
  `x-ratelimit-reset` one hour ahead (epoch seconds); `secondary` answers `403` with
  `retry-after: 3600`; `null` ends it. Applied after the token check.
- `addTokens`: `[{token, push}]` more tokens for the repository.

## The echo API (spec p6/10 C20)

On the hosts `api.stand-in.test` and `api-private.stand-in.test`, `/echo` and every path under it, with any
method (`GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`, …), answer the request as JSON
(`Content-Type: application/json; charset=utf-8`):

- `method`; `path`, the request path as received, without the query and not decoded
  (`/echo/items/a%2Fb%3Fc%23d`); `query`, the parsed query, a repeated name as an array of its
  values (`tags=a&tags=b` is `{"tags": ["a", "b"]}`); `headers`, every request header by its
  lower-case name (repeated ones joined with `, `); `body`, the request body parsed as JSON when it
  parses, else its text, `null` when empty. Bodies above 4 MiB answer `413`.

Query parameters steer the answer (they are echoed too):

| Parameter | Does |
|---|---|
| `status` | The answer's status, `200`–`599` (default `200`); `204` and `304` have no body |
| `failTimes=<n>` | Only the first `n` requests with this request's `X-Acc-Tag` (untagged requests count together) answer `status`; later ones `200` |
| `delayMs` | Waits that long before answering, `0`–`60000` |
| `type` | `json` (default); `text`: `text/plain`, the line `<method> <path>`; `binary`: `application/octet-stream` |
| `size` | That many padding bytes added to the answer (`json`: a `padding` string member), `0`–`16777216` |
| `redirect=<location>` | Answers `302` with `Location: <location>`, whatever `status` says |
| `echoQuery` | Also answers `rawQuery`, the query string as received (any value but `false` or `0`) |

An invalid value is `400 {message}`; the request is still recorded. Any other path on these hosts
is `404`.

Every request that carries an `X-Acc-Tag` header is recorded before it is answered (so a request
whose answer is delayed past the caller's timeout is in it): `{method, path, query, headers,
body}`, the same members as the answer, read with `GET /_admin/echo/requests?tag=<tag>`. The
record is bounded: at most 10000 requests and 64 MiB, the oldest dropped first; `failTimes` keeps
the counts of the last 10000 tags. Unlike the GitHub API's record, this one holds the headers as
sent, `Authorization` included: the cases check what a credential put on the wire, and every
credential they send is a test value.

## The test-only CA

`certs/` holds `ca.test-only.pem` (the CA certificate the test stacks trust, `KN_TLS_EXTRA_CA_FILE`),
`github-stand-in.test-only.pem` and `github-stand-in-key.test-only.pem` (the leaf and its key, for
the stand-in's three names only: SAN `DNS:github-stand-in, DNS:api.stand-in.test,
DNS:api-private.stand-in.test`, EKU serverAuth). ECDSA P-256, valid for about 20 years.

The CA can vouch for those three names only: `nameConstraints=critical,permitted;DNS:github-stand-in,
permitted;DNS:api.stand-in.test,permitted;DNS:api-private.stand-in.test`, with
`basicConstraints=critical,CA:TRUE,pathlen:0` and `keyUsage=critical,keyCertSign,cRLSign`. Its
private key existed only in a `mktemp -d` directory while `gen-certs.sh` ran, and was never written
under the repository or committed: no one can mint another certificate under it. To rotate, run
`./gen-certs.sh` (it replaces all three files with a new CA), rebuild
`compose/test-ca-bundle.test-only.pem` as `compose/overlays/p4.test.yaml` says, and commit them; the test
stacks trust the new CA only once `compose/github-stand-in.yaml` pins an image built with the new
leaf. Only test overlays
mount the CA; a dev stack never trusts it (spec C18).

## Conformance against github.com

`conformance.mjs` runs every §7 call in the order the connector makes them on a scratch branch
`kn-conformance/<random>` of a real repository, and compares the transcript with
`conformance/expected.json`: per call the step name, the status, which of `x-ratelimit-remaining`,
`x-ratelimit-reset` and `retry-after` are present, the shape of each §7 field, and checks computed
locally (the blob and tree ids are git's, the emptied tree disappears, the ref moved, the token's
`permissions.push`). Never a body text, an object id, a header value or the token. It closes its
pull request and deletes its branch at the end, also after a failure; the closed pull request
stays in the repository (GitHub cannot delete one). Exit `0` on a match, `1` with the differing
steps and fields (no values), `2` on usage.

```bash
node conformance.mjs --self-test                     # against a stand-in started in-process
KN_GITHUB_CONFORMANCE_TOKEN=… node conformance.mjs --repo <owner>/<scratch> --empty <owner>/<empty> \
  [--foreign <owner>/<name>] [--api https://api.github.com] [--out transcript.json]
```

- `--repo`: a scratch repository with at least one commit and one file.
- `--empty`: a repository with no commit that the token can read: public, or in the token's grant.
- `--foreign` (optional): a private repository the token cannot see. Default: a name under
  `--repo`'s owner that does not exist; GitHub answers both with the same `404`.

`node --test` runs the self-test and requires `expected.json` exactly.

### What Craig provides (once, before slice p3/15 is marked built)

1. Two scratch repositories on github.com: one with a commit (a README is enough), one empty and
   **public** (so a token scoped to the first can read it; a private one works if the token also
   holds it).
2. A fine-grained personal access token on the first repository only: Contents read and write,
   Pull requests read and write, Metadata read. Store it as the kn-dev repository secret
   `KN_GITHUB_CONFORMANCE_TOKEN`.
3. Dispatch the `github-conformance` workflow with `repo`, `empty` (and `foreign`, `api` if
   needed). It fails unless the transcript equals `expected.json` and uploads only the transcript.
   Record the result in spec p3/15's status line and p3/05 C17. A difference means the stand-in or
   `expected.json` is wrong: fix both in one PR.
