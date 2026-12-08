# Security policy

## Reporting a vulnerability

Please **do not** report a security vulnerability in a public issue, discussion or pull request.

Report it privately through GitHub: on this repository's **Security** tab, choose **Report a
vulnerability** ([direct link](https://github.com/kelta-io/kn-dev/security/advisories/new)). Only
the maintainers can see the report.

Please include:

- the component (`kn-core`, `kn-identity`, `kn-edge`, …) and the commit or platform version;
- what an attacker can do, and under what conditions (which credential, which tenant, which
  topology);
- the steps or a proof of concept that reproduces it;
- any fix or mitigation you suggest.

You can expect an acknowledgement within a few days. We will keep you informed while we work on
a fix, agree a disclosure date with you, and credit you in the advisory unless you ask us not to.

## Supported versions

Kelta Next is pre-1.0. Fixes land on `main` and in the next platform release
(`platform/v<YYYY>.<M>.<n>` tags); older releases are not patched.

## Scope

In scope: everything in this repository, including the module SDKs and their read-only mirrors
(`kelta-io/kn-sdk-rust`, `kelta-io/kn-sdk-web`). Of most interest are cross-tenant access, an
authentication or authorization bypass, a secret reaching a response, log or event, and the edge
accepting a request it should refuse.

Out of scope: the dev and test stacks' fixed credentials and keys (every `*.test-only.pem` file
and the defaults in `compose*.yaml` are public on purpose and must never be used in a real
deployment), and findings that need an already-compromised operator account or host.

## How security-sensitive code is handled

The paths in [`.github/security-paths.yaml`](.github/security-paths.yaml) (identity, the edge,
authorization, the vault, the module host, CI and more) need a code owner's review before any
change to them merges.
