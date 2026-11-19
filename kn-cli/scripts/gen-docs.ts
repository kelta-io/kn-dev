/**
 * Writes `docs/commands.md` from the command definitions (kn-dev spec p5/22 C5):
 * `pnpm run gen:docs`. `src/commands/docs.test.ts` fails when the checked-in copy is stale.
 */
import { writeFileSync } from 'node:fs';

import { COMMANDS, GROUPS } from '../src/cli.ts';
import { buildManifest } from '../src/commands/manifest.ts';
import { renderReference } from '../src/commands/reference.ts';
import { DEV } from '../src/testing/fakes.ts';

const manifest = buildManifest(COMMANDS, DEV);
writeFileSync(new URL('../docs/commands.md', import.meta.url), renderReference(manifest.commands, GROUPS));
