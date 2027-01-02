# ops — One command to a signed-in Kelta Next on a new developer's computer

> **Status:** 🟡 kn-dev part built (2027-01-01), in the PR that waits for Craig's security review. Open: the
> next pin of `distribution.yaml`, then the website (C9). §5's three questions were built as recommended; Craig
> has not answered them one by one and can still change them.
> **Security slice:** it lets a known password work without a forced change on a local stack, and
> changes `kn bootstrap`, a credential read and the shell client's redirect rule in `kn-identity/`
> (a listed path). The PR waits for Craig's review (rule 10).
> **Repos (directories of kn-dev):** the root (`dev`, `compose.yaml`), `compose/overlays/`, `scripts/`
> (`start.sh`), `kn-identity/`, `kn/tests/`, `acceptance/quickstart/`, `.github/`; and the website,
> `kelta-marketing/` of `kelta-io/kelta` (C9) · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session.
> **Reference:** none. Today's Kelta has no such command, so there is no inventory row.
> **Source checked:** kn-dev `main` at `5700f045f`. The steps in §1 were followed on an Apple M5 Pro with
> Docker Desktop, from a fresh clone.

**Where it fits.** The simplification and completeness plan (`specs/ops/simplification.md`, kelta-io/kn-dev
pull request 1324) asks for this in section 12, step 1: "the quick start pulls published images". This
spec is that step. It also closes the sign-in half of the operator finding "first-hour settings" (§3, C4).
It does not cover the local loop for a module (C5 there), sandboxes, seed data or a production guide.

## 1. Scope

**The job.** A new developer clones the repository and runs one command. The stack starts, the command
waits until sign-in really works, prints the address, the username and the password, and opens the browser.

```text
$ ./dev
  Looking for the newest published version of this checkout
  Starting (published version 5700f045f)

Kelta Next is ready.

  Address    http://localhost:8080/dev/
  Username   admin@example.test
  Password   kn-dev-correct-horse-battery

  If you changed the password in the app, use yours.
  For this computer only: published version 5700f045f. Stop: ./dev stop. Start again empty: ./dev reset.
```

**From the website, with no source code.** The website shows one line to paste. It does the same job for a
person who has not cloned anything:

```bash
curl -fsSL https://kelta.io/kn/start.sh | sh
```

**It needs** curl, bash and Docker with Compose v2, and git for the clone. No account, token, Node, Rust,
Python, hosts file edit or certificate.

### 1.1 What a new developer does today

| # | Step | What happened |
|---|---|---|
| 1 | Install and start Docker | Needed in both designs |
| 2 | Clone | 11 s (63 MB with `--filter=blob:none`) |
| 3 | `docker compose up --build --wait`, as the README says | Built for 22 minutes with nothing cached, and took up to 10.8 GiB of Docker's memory. Then it failed on step 4 |
| 4 | Free ports 5432 and 4222, or find the variables that move them | This computer already ran Postgres on 5432, so Docker stopped with "address already in use". It names the port, not the variable that moves it |
| 5 | Open `http://localhost:8080/dev/` by hand | **Dead end: "Sign-in error. The sign-in request is not valid."** No page or log line says what to do |
| 6 | Find `scripts/stack-origin.sh` | Only the agents' guide `.claude/docs/stacks.md` says it must be run once per stack. The README does not |
| 7 | Run it with `ADMIN_PASSWORD` | Refused: the password must be changed first, so set `NEW_PASSWORD` |
| 8 | Invent a password of 15 or more characters and run it again | Works, in 1 s. It also needs `jq` and `openssl` |
| 9 | Open the address again and sign in | Home, empty. The password in the README no longer works |

**So the README's quick start cannot sign in on any computer.** Eight steps follow the Docker install, two
of them written nowhere a new developer looks.

**The website has no command that works alone.** Its Kelta Next page shows `docker compose up --build --wait`,
which needs the clone and ends at step 5.

### 1.2 What else was measured

| Question | Answer |
|---|---|
| Can the images be pulled with no account? | **Yes.** `ghcr.io/kelta-io/kn` and `kn-shell` answer anonymously for each of the last 12 commits of `main` |
| How much is the download? | 163 MB for the two, and 167 MB for Postgres and NATS. The 163 MB took 13 s here |
| How long until healthy from published images? | 17 s with the images on disk |
| Which processor are they for? | amd64 only. On Apple silicon Docker Desktop translates them: Home loads in 0.4 s, and its API calls take 15 to 100 ms |
| Memory used | About 1.2 GB for all four containers. The source build took up to 10.8 GiB |
| When does a commit get its images? | When `main`'s CI run ends at the latest: 22 to 158 minutes in the last 15 runs, 35 in the middle |
| Does sign-in need TLS? | No. On an `http` loopback issuer the session cookie is not `Secure`, and browsers treat `localhost` as secure |
| Does Docker always report a port that is taken? | **No.** Beside a program on `[::1]:port` or `*:port`, Docker binds `127.0.0.1:port` with no error. `localhost` in the browser may then open the other program |
| Can the stack start without the source code? | **Yes.** Beside the images it needs four files, 15 KB in all, and GitHub serves any file of a commit with no account |
| Is there a released version to hand out? | **No.** No `platform/v*` tag exists. `distribution.yaml` on `main` pins one version by image digest, and a gate runs on each pin |

### 1.3 The design in short

| Question | Decision | Why |
|---|---|---|
| What is the command? | `./dev` at the root, a bash script around the `compose.yaml` that exists | It is there after a clone. `kelta` must be installed first and is a client of a running platform. `docker compose up` cannot pick an image, print last or open a browser |
| Pull or build? | **Pull** the newest published version that fits the checkout. `--build` builds it | A 330 MB download against a 22-minute build |
| Who makes the tenant and the admin? | `kn bootstrap`, as now | One way to make the first tenant |
| How does the password stay usable, and only locally? | `kn bootstrap` may store it as a **loopback-only** credential (C1, C2) | kn-identity refuses it wherever the issuer is not this computer. It does not depend on the script, a flag or a warning |
| How does sign-in accept the address? | The platform's own address is enough (C3). `kn bootstrap` writes it (C4) | It removes the hidden step for every install, not only this one |
| Host names and TLS | `http://localhost:<port>`, as now | Nothing to trust or edit |
| Windows | In WSL 2, with the same script | Docker Desktop for Windows uses WSL 2 by default, and a Windows checkout breaks the repository's symlinks |
| Sample data | None in this slice | §5, Q1 |
| How does the website start it without the source? | `scripts/start.sh` on `main` fetches the pinned version's own `dev`, which fetches its own compose files (R19 to R24) | One command to maintain, not two. Nothing new to build or publish |

### 1.4 What was tried

A throwaway prototype of `./dev` ran the tests of §6 on the published images. It stood in for C1 to C4 with a
claim link and `scripts/stack-origin.sh`. All 22 fast checks and all 6 end-to-end cases passed. A fresh clone
to a signed-in Home took 24 s with the images on disk. The website's command, in an empty folder, had a ready
stack in 16 s, and in 5 s when run again. It ran the version pinned today, whose `dev` was the prototype's.
The prototype did not build C1 to C4. It was not merged.

## 2. Rules

### A. The command

| # | Rule |
|---|---|
| R1 | `./dev` starts the stack, waits for R8, prints the address, username and password, and then opens the address. `--no-open` opens nothing. Exit `0` only when R8 held |
| R2 | The other commands are `stop` (keeps the data), `status`, `logs [service]` and `reset` (R12). Any other word or option exits `2` and changes nothing |
| R3 | It needs bash 3.2 or newer, git, curl and Docker with Compose v2, on macOS, Linux and WSL 2. It installs nothing and changes nothing outside the checkout's git directory and Docker |
| R4 | **Image.** It takes the newest commit from `HEAD` back along first parents, 30 at most, whose `kn` and `kn-shell` images are both on disk or in the registry. It asks the registry with no account, so an expired `docker login` cannot break the check. It runs both images of that one commit |
| R5 | It never builds unless asked. `--build` builds both images from the checkout |
| R6 | **An image runs only with its own compose files.** The search stops at a commit where `compose.yaml`, `compose/infra.yaml`, `compose/postgres/` or `compose/kn/` differ from the checkout, because a `kn` refuses a variable it does not know. Then it starts nothing and says that a commit's images take about 40 minutes, and that `--build` works now |
| R7 | When the checkout's code differs from the chosen commit, it says so and names `--build` and `scripts/dev-native.sh` |
| R8 | **Ready** means: Compose reports every service healthy, the tenant's page answers `200`, and the shell's own sign-in request on this address is accepted (`302` to the sign-in page). That request is what failed in §1.1, step 5 |

### B. When something is in the way

| # | Rule |
|---|---|
| R9 | Docker missing, Docker not running, no Compose v2, or under 2 GB of Docker memory: one sentence with the problem, one with what to do, exit `1`, nothing started |
| R10 | **Ports.** A default port that is taken on `127.0.0.1` **or** `[::1]` is passed over for the next free one, and the command says so. This holds for 8080, 5432 and 4222. A port the person set (`KN_DEV_*_PORT`) is never moved: if it is taken, the command names the variable and exits `1` |
| R11 | **A second run** keeps the ports, the account and the data. On a running stack it prints the sign-in and opens the browser again. After a `git pull` it starts the newer version on the same data |
| R12 | `reset` deletes this stack's containers and volumes and nothing else. It asks for the word `yes`. With no terminal it refuses without `--yes` |
| R13 | A service that stops shows its own last lines, and the command says where the full log is and names `reset`. No password is printed and no browser opens |
| R14 | A linked git worktree has a stack of its own: its own compose project, ports and data. `dev` chooses the project and the ports, and `scripts/dev-native.sh` asks it, so there is one rule and `dev` stays one file (R20): `./dev env` prints both as exports and needs no Docker. A port this stack had is tried first and moves like a default one when it is taken. A port that another worktree keeps is passed over, even while that stack is stopped |

### C. What does not change

| # | Rule |
|---|---|
| R15 | `docker compose up --build --wait` still works, and from this slice it gives a stack that can sign in |
| R16 | A published port binds to `127.0.0.1` only |
| R17 | `kn bootstrap` with `KELTA_BOOTSTRAP_ADMIN_PASSWORD` and without C1's variable still forces a change at the first sign-in (p1/09b) |
| R18 | The gate, test and split stacks keep first access by claim link and never set C1's variable |

### D. From the website, without the source code

| # | Rule |
|---|---|
| R19 | `scripts/start.sh` is a small POSIX `sh` script. It reads the commit and the two image digests from `distribution.yaml` on `main`, fetches `dev` **of that commit**, and runs it with the arguments it was given (`\| sh -s -- --no-open`) |
| R20 | `dev` then fetches the stack's files of the same commit and runs the two images **by digest**. So the command, the files and the images are always one version, as R6 asks |
| R21 | Everything goes in one folder, `~/.kelta-next` (`KN_DEV_HOME` moves it), and in Docker. Nothing is put on the `PATH`, and the folder it ran in is left alone. The stack has its own compose project, `kelta-next-local`, so it never meets a checkout's |
| R22 | The last lines name the command that is now on disk: `~/.kelta-next/dev stop`, and `reset`. R1 to R16 hold, except R4 and R7 (the version is the pinned one), and `--build` says that it needs the source and how to get it |
| R23 | Running the website's command again moves to the version pinned now, on the same data. `~/.kelta-next/dev` alone starts the version it has and needs no internet |
| R24 | The work is in one function that the last line calls, so a download that stops halfway runs nothing. Each fetch is HTTPS only, follows no redirect and has a timeout. When one fails, nothing starts |

## 3. Changes to the product

| # | Change | Why |
|---|---|---|
| C1 | **`KN_BOOTSTRAP_LOCAL_PASSWORD=true`** makes `kn bootstrap` store `KELTA_BOOTSTRAP_ADMIN_PASSWORD` without `force_change` and marked **loopback-only** (a new column of `identity.password_credential`, default `false`). Unless the host of `KELTA_AUTH_ISSUER_URI` is a loopback host (`config::is_loopback_host`, which exists), it exits `78` and writes nothing. Without a password the variable does nothing. An admin who has a credential keeps it | The password in the README works as printed, with no form in between |
| C2 | **A loopback-only credential counts only on this computer's own address.** The issuer's host must be a loopback host, and the request must have come to that same host and port (the edge's `X-Forwarded-Host`, which kn-identity already reads). Otherwise every password check treats it as a wrong password: the same answer and timing, and one security log line. Both reads of the credential go through one row mapper, which reads the mark. The check itself is in `signin::check_credential`, the one place that verifies a stored password: the form, direct login, both password changes and the federation link confirmation call it. Setting a password in any way clears the mark. The way back in is `kn bootstrap --reset-admin-credential --claim-link-out`, which exists | A stack that starts on a laptop can later get a public address, with its database. C1 alone would leave the known password working there. The host check stops a web page that points its own name at `127.0.0.1` (DNS rebinding) |
| C3 | **The platform's own address is a sign-in address.** For the shell's client (first party, rule `origin-tenant-callback`), kn-identity also accepts `{base}/{slug}/auth/callback`, where `{base}` is `platform.ui-base-url`, or `platform.public-base-url` when that is blank, and `{slug}` is the issuer's tenant. The same origin counts as listed in `identity.cors.allowed-origins`, and for sign-out. `{base}` counts only as a bare origin, `https` or a loopback host. Lists that hold the address already keep working | Three settings had to agree, and two held a copy of the third. Storing `identity.clients` also freezes the whole list, so a client that a later version adds never appears. p9/10 R27 already accepts custom hosts this way |
| C4 | **`KN_BOOTSTRAP_APP_URL`** (optional) makes `kn bootstrap` write `platform.public-base-url`, through core's settings service, audited as the other bootstrap writes. It writes when the setting is blank, or when both the stored and the new value are loopback addresses: a local stack may move its port. Otherwise it keeps the stored value and says so | Mail links, module calls and, from C3, sign-in need this one value. A production install can set it the same way |
| C5 | **`compose.yaml`**: `kn-bootstrap` gets C1's and C4's variables. The images become `${KN_IMAGE:-kelta-next/kn:dev}` and `${KN_SHELL_IMAGE:-kelta-next/kn-shell:dev}`, the names the gate overlay uses | `./dev` picks an image without another compose file |
| C6 | `compose/overlays/test.yaml` leaves out C1's variable. `compose/overlays/gate.yaml` leaves out C1's and C4's. Both name it with no value, which Compose does not pass to the container. `!reset` on one name does not work here: once two files have merged an `environment`, Compose ignores it (seen with v5.7.1). `compose.split.yaml` gets neither | A gate may run an older pinned `kn`, which refuses a name it does not know (`78`). Installs copy the split file |
| C7 | `scripts/dev-native.sh` needs `ADMIN_PASSWORD` only when its Vite port is not 5173. It takes its project and ports from `./dev env`, so it is the stack of `./dev` with `kn` on the host | C4 does the rest |
| C8 | `scripts/start.sh` (new, a security path), and `dev` learns to run from a folder that is not a checkout | R19 to R24 |
| C9 | **The website**, in `kelta-io/kelta`: `/kn/start.sh` answers `302` to `https://raw.githubusercontent.com/kelta-io/kn-dev/main/scripts/start.sh`, and is not cached. The Kelta Next page shows the line with a copy button, how to read the script first, and how to stop and remove it. The `docker compose` line there goes | The website holds no copy that could grow old. The script has one home |

**Order.** kn-dev first. Then a new pin of `distribution.yaml`, because today's pinned version has neither `dev`
nor C1 to C5. Then the website. Until that pin, `start.sh` says that the version cannot be fetched, and the nightly
job leaves its end-to-end case out.

### Who could misuse it

| Attempt | What stops it |
|---|---|
| Someone deploys with `compose.yaml` and a real address | `kn bootstrap` exits `78`, and `kn` does not start without it (C1) |
| The address of a local stack changes to a public one later | The credential stops working (C2) |
| A web page points its own host name at `127.0.0.1` and signs in with the known password | The request's host is not the issuer's, so the password is wrong (C2). **Tried on today's stack:** the edge serves the sign-in page under any `Host`, and a post under a foreign host and origin is accepted |
| A web page posts the sign-in form from its own address | It needs the form's `auth_request`, a random value it cannot read from another origin. C3 adds only the stack's own address |
| Someone else on the network opens the stack | The port binds to `127.0.0.1` (R16) |
| A tunnel or proxy makes `localhost` reachable from outside | **Not stopped.** The issuer is still loopback. The command says "for this computer only" |
| Another user of the same computer signs in | **Not stopped.** It is a development stack with published keys. Never put real data in it |
| Someone swaps the script that the website's command runs | It is a file on `main`, which changes only through a pull request, and its path needs Craig's review. A GitHub release asset has no such guard: any token that can write to the repository can replace it |
| Someone swaps an image | The digests come from `distribution.yaml` on `main`, and `distribution.py check` fails when a digest is not that commit's image. The file is not a listed path, so a pin can merge without Craig's review, as now |
| Someone changes the website | **Not stopped.** Whoever controls the website controls the line that people paste. That is true of every such command |

**Checking before running.** `start.sh` is short and made to be read: open the address in a browser, or save it
and run it with `sh start.sh`. A checksum beside it would come from the same place, so it would prove nothing more.

The signing and encryption keys in `compose.yaml` are as well known as the password. Nothing refuses them
under a public issuer today. That is outside this slice and worth a spec of its own.

## 4. Not done here

| What | Why |
|---|---|
| arm64 images | Translation is fast enough (§1.2), and a second release build would double the image job. Linux on arm64 needs QEMU registered, or `--build` |
| A moving tag such as `:main` | It could be newer than the checkout's compose files (R6), and it needs a change to the release jobs |
| The newest release in `distribution.yaml` | It is four days older than `main` now, and its `kn` may refuse the checkout's compose files |
| A native Windows script | WSL 2 covers it. Without WSL, `docker compose up --build --wait` remains (R15) |
| Codespaces and a remote Docker host | The address would not be `localhost`, so C1 refuses |
| Files, mail, MCP and the CLI download in this stack | Each needs another service. They stay in the overlays |
| Filling in the password for the person | They asked to see it. The browser can store it after the first sign-in |

**Rejected: make the password permanent from the script**, by redeeming a claim link with it, as the
prototype did. It needs no product change. It also has no guard: the same lines work against any address, and
nothing marks the password as local.

**Rejected for the website:**

| Way | Why not |
|---|---|
| `docker compose -f oci://…`, a compose file published to the registry (not tried) | It cannot move a taken port, wait for sign-in, print the password or open the browser. It is the best start for native Windows later |
| `docker run` of an installer image | It needs control of the person's Docker, and it cannot open a browser |
| The `kelta` CLI | It is a 90 MB download and a second step, and it is the client of a platform that already runs |
| The `kn` binary of the rolling GitHub release | It still needs Postgres, NATS and the shell |
| One script with everything inside, as a release asset | It needs a job to build and publish it, and has the weaker guard named in §3 |

## 5. Open questions

For Craig.

| # | Question | Recommendation |
|---|---|---|
| Q1 | Should a new stack hold a small sample app? | **Not in this slice.** Home is empty after sign-in, so a sample would help. But the only one, `samples/tasks`, is two objects and five records with no page, flow or report. Installing it also needs a signed-in step in the command. Write a better sample first, then add it here with `--empty` to skip it |
| Q2 | Is WSL 2 enough for Windows? | **Yes**, until a developer without WSL asks |
| Q3 | Which version should the website's command start? | **The version pinned in `distribution.yaml`.** It exists now, it is a few days old at most in practice, and the gate runs on it. The other choice is to wait for the first platform release and hand out releases only. That is safer for a visitor's first look, but there is no release yet. Moving to releases later changes `start.sh` and nothing that people paste |

Decided by the request, and listed so that the review sees it: the default password is printed and works
with no forced change.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R8, C1–C5 together | `one command on a fresh clone prints a sign-in that works` | `acceptance/quickstart` (a real stack and browser) |
| R11 | `a second run is quick and keeps the account`, `stop and start keep the data` | same |
| R10, C4 | `another port on the same data still signs in` | same |
| R12 | `reset leaves no container and no volume` | same |
| R19–R22, C8 | `one command in an empty folder, with no source code, prints a sign-in that works` | same |
| R1, R8 | `test_it_prints_the_sign_in_and_opens_the_browser_last` | `scripts/test_dev.py` (a fake Docker) |
| R2 | `test_an_unknown_word_changes_nothing`, `test_stop_keeps_the_data` | same |
| R4, R5 | `test_it_never_builds_unless_asked`, `test_build_uses_the_checkout`, `test_offline_says_so` | same |
| R4, R7 | `test_a_commit_without_images_takes_its_nearest_published_ancestor` | same |
| R6 | `test_an_image_never_runs_with_another_versions_compose_file` | same |
| R9 | `test_docker_not_running`, `test_too_little_memory` | same |
| R10 | `test_a_busy_default_port_is_passed_over_on_either_loopback_address`, `test_a_port_the_person_set_is_never_moved` | same |
| R11 | `test_a_second_run_keeps_the_ports_and_opens_again` | same |
| R12 | `test_reset_asks_first` | same |
| R13 | `test_a_service_that_stops_shows_its_own_log` | same |
| R14 | `test_a_linked_worktree_has_a_stack_of_its_own`, `test_both_loops_of_a_checkout_share_one_stack`, `test_a_port_it_had_moves_when_another_program_took_it` | same |
| R19, R20 | `test_it_runs_the_pinned_digests_with_the_files_of_their_commit` | same |
| R21, R22 | `test_it_needs_no_source_code`, `test_building_needs_the_source` | same |
| R23 | `test_running_it_again_moves_to_a_newer_pin` | same |
| R24 | `test_half_a_script_runs_nothing`, `test_a_fetch_that_fails_starts_nothing` | same |
| R3 | `test_every_script`, which then reads `dev` too | `scripts/test_portable_shell.py` |
| R15, R16, R18, C5, C6 | `the_dev_stack_keeps_its_password_on_loopback_only`, `only_the_dev_stack_sets_the_local_password`, `the_gate_overlay_resets_the_bootstrap_names` | `kn/tests/compose.rs` |
| R17, C1 | `bootstrap_password_sets_force_change` (exists), `a_local_password_needs_a_loopback_issuer`, `a_local_password_is_marked_and_not_forced`, `a_password_without_the_variable_is_not_marked` | `kn-identity-admin::bootstrap::tests` |
| C2 | `a_loopback_only_credential_is_a_wrong_password_under_a_public_issuer` and `…_from_another_host`, each for the sign-in form, direct login and the password change; `setting_a_password_clears_the_mark` | `kn-identity::it::password` |
| C3 | `the_platform_address_is_a_callback_for_the_shell_client_only`; refused: another path, slug, port or client, `http` off loopback, a base with a path. `the_platform_address_is_listed_for_sign_out_and_cors` | `kn-identity::oidc::redirect::tests` |
| C3 | `a_fresh_install_signs_in_with_only_the_public_base_url` | `kn/tests/identity.rs` |
| C4 | `the_app_url_is_written_when_blank_or_loopback`, `a_public_address_is_never_replaced` | `kn-identity-admin::bootstrap::tests` |
| C7 | By hand: `scripts/dev-native.sh` with no `ADMIN_PASSWORD`, then sign in through the Vite shell | recorded in the slice's PR |
| C9 | The website's own tests: the address answers `302` to the script. By hand once: the line from the page, pasted on a computer with no clone | `kelta-io/kelta` |

**When they run.** The fast checks run with the other tooling tests on each PR that touches `scripts/`, and
from this slice on one that touches `dev` (`monorepo/affects.toml`). The end-to-end suite runs every night on
`main`'s images, as the job `Quick start` of `nightly.yml`, and on dispatch. It uses a GitHub-hosted
`ubuntu-latest` runner, as the UI core benches do: that is the closest thing to a new developer's computer,
and the project's own runners have a remote Docker daemon, whose ports are not on their `localhost`. A PR
cannot run it, because it has no images.

## 7. Contracts touched

None in `kn-protocol/`. Two new bootstrap variables (C1, C4), declared in `kn-identity`'s `config::VARS`, and
one identity migration (C2). The descriptions of `identity.clients`, `identity.cors.allowed-origins` and
`platform.public-base-url` change their text for C3.

## 8. Docs to update

With the slice: `README.md` → Quick start (`./dev` and three lines on what it prints), `CONTRIBUTING.md`
(which loop to use when), `.claude/docs/stacks.md` (dev stack, stack origin, native loop),
`.claude/docs/kn-binary.md` (bootstrap), `.claude/docs/ci.md` (the nightly job), `kn-identity/CLAUDE.md` and
`.claude/docs/secrets.md`, the notes of V6.3.2 and V6.4.1 in `kn-identity/docs/asvs.json`,
`acceptance/quickstart/README.md`, `.github/security-paths.yaml` (`/dev` and `/compose.yaml`, which decide where
the known password is used, and `/scripts/start.sh`, which decides what a visitor runs), and this status line.
