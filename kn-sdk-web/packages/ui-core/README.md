# @kn/ui-core

The shared UI core (kn-dev spec p2/46) for the web: `kn-ui-core` compiled to WASM, and the TS
driver that runs it. The core is sans-I/O: it takes one `core-input.v1` document at a time and
answers render patches and effects; the driver carries out the effects through a `Host` and
hands each answer back.

```ts
import { createDriver, loadUiCore } from '@kn/ui-core';
const core = await loadUiCore(catalog, manifest, context);
const driver = createDriver({ core, host, onPatch: (patch) => store.apply(patch) });
driver.send({ kind: 'open', target: { view: 'acme.page' } });
```

Importing the package fetches nothing; `loadUiCore` compiles the WASM. The shell CSP needs
`'wasm-unsafe-eval'`, which it already allows.

- `wasm/` is the committed build of `kn-ui-core-wasm`: never edit it. Rewrite it from the kn-dev
  root with `kn-ui-core/scripts/write-built.sh`, which builds it in a `linux/amd64` container
  (CI's bytes on any host), proves it, and rebuilds `@kn/mcp-view` too. CI's `UI core WASM` job
  builds the same and fails unless they equal the committed ones; its artifact
  `ui-core-wasm-<sha>` holds the files to commit.
- `src/host/` (a security path) decides which effect reaches which host capability, and checks
  again the paths and URLs the core's egress policy already checked.
- `src/conformance.test.ts` replays kn-protocol's `ui/conformance/render/` on the committed
  WASM.
