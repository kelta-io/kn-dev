// The setup bundle's copy (spec p2/41 → Copy): `mfe/setup/messages/en.json` is the seed of the
// `ui-messages` rows kn-core vendors, and every `t()` key the bundle uses has an entry there (B11).
// Until the shell's catalog reads `GET /api/ui/messages`, each block and record action carries this
// map, and the shell adds it when it loads them, so nothing renders a raw key meanwhile.
import type { Messages } from '@kn/ui';
import en from '../messages/en.json' with { type: 'json' };

export const SETUP_MESSAGES: Messages = en;
