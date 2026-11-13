// The system resource types the setup blocks' own API calls name (JSON:API `type`s and record
// paths of kn-core's embedded collections). They are protocol, like a path, never a choice a view
// makes: which collection a block shows, which route a link opens and which choices it offers are
// props. B12 (`scripts/check-bundles.mjs`) refuses a seeded route or routed collection name as a
// literal anywhere else in `mfe/setup/src`.
export const COLLECTIONS = 'collections';
export const PROFILES = 'profiles';
export const COMPONENTS = 'components';
// A module's installs (kn-dev spec p4/03 C1): the catalog page names a module component's version.
export const TENANT_MODULES = 'tenant-modules';
export const THEMES = 'ui-themes';
export const SLOT_ASSIGNMENTS = 'ui-slot-assignments';
export const VIEWS = 'ui-views';
// The vault's resources (kn-dev spec p3/05 C11, C15).
export const CREDENTIALS = 'credentials';
export const CREDENTIAL_TYPES = 'credential-types';
export const CREDENTIAL_TESTS = 'credential-tests';
export const PLATFORM_CREDENTIALS = 'platform-credentials';
export const PLATFORM_CREDENTIAL_TESTS = 'platform-credential-tests';
// The git connector's resources (kn-dev spec p3/15 C3, C9, C15): the saves, and the drift job's
// scheduled job and its runs. `config-git-drift` is the scheduled job core seeds in every tenant.
export const CONFIG_GIT_PUSHES = 'config-git-pushes';
export const SCHEDULED_JOBS = 'scheduled-jobs';
export const JOB_RUNS = 'job-runs';
export const CONFIG_GIT_DRIFT_JOB = 'config-git-drift';
// The flow designer's resources (kn-dev spec p3/13 C8, C10, C15–C18): flows, their catalogs, runs
// and steps, the users a flow may run as, and the job type a flow's schedule runs.
export const FLOWS = 'flows';
export const FLOW_TOOLS = 'flow-tools';
export const TRIGGER_TYPES = 'trigger-types';
export const FLOW_RUNS = 'flow-runs';
export const FLOW_RUN_STEPS = 'flow-run-steps';
export const USERS = 'users';
export const FLOW_RUN_JOB_TYPE = 'flow.run';
