# Rate admission clock provider

`kn_infra.rate_clock_sample_v1()` for finite rate limits (`specs/p2/18-clock-source-contract.md`):
a C extension over Linux `CLOCK_BOOTTIME`, and a PostgreSQL image that carries it.

- The stock database needs none of this. With no finite limit set, nothing calls the function.
- A cluster operator installs it: the image's `20-kn-rate-clock.sh` runs as the superuser on an
  empty data directory. `kn migrate` and `kn serve` never do.
- After that, `kn rate-admission install` records the authority and `kn rate-admission check` reads
  the state.
- `smoke.sh` builds the image and checks the ABI and the grants on a fresh cluster.

The `clock-provider` workflow pushes `ghcr.io/kelta-io/kn-postgres-clock:<commit>` from `main`.
`compose/overlays/p2.yaml` pins that image by digest.
