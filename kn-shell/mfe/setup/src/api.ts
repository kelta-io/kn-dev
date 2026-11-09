// The system resource types the setup blocks' own API calls name (JSON:API `type`s and record
// paths of kn-core's embedded collections). They are protocol, like a path, never a choice a view
// makes: which collection a block shows, which route a link opens and which choices it offers are
// props. B12 (`scripts/check-bundles.mjs`) refuses a seeded route or routed collection name as a
// literal anywhere else in `mfe/setup/src`.
export const COLLECTIONS = 'collections';
export const PROFILES = 'profiles';
export const COMPONENTS = 'components';
export const THEMES = 'ui-themes';
export const SLOT_ASSIGNMENTS = 'ui-slot-assignments';
export const VIEWS = 'ui-views';
// The vault's resources (kn-dev spec p3/05 C11, C15).
export const CREDENTIALS = 'credentials';
export const CREDENTIAL_TYPES = 'credential-types';
export const CREDENTIAL_TESTS = 'credential-tests';
export const PLATFORM_CREDENTIALS = 'platform-credentials';
export const PLATFORM_CREDENTIAL_TESTS = 'platform-credential-tests';
