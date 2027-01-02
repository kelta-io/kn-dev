// The system resource types the setup blocks' own API calls name (JSON:API `type`s and record
// paths of kn-core's embedded collections). They are protocol, like a path, never a choice a view
// makes: which collection a block shows, which route a link opens and which choices it offers are
// props. B12 (`scripts/check-bundles.mjs`) refuses a seeded route or routed collection name as a
// literal anywhere else in `mfe/setup/src`.
import type { FormulaUsedBy } from '@kn/blocks';

export const COLLECTIONS = 'collections';
export const PROFILES = 'profiles';
// `auth-method-mfa.v1`'s `required` values (kn-dev spec p5/05 C14): protocol, like a type. The last
// one is also the member that lists the profiles.
export const MFA_REQUIRED = ['never', 'always', 'profiles'] as const;
export const COMPONENTS = 'components';
// A module's installs (kn-dev spec p4/03 C1).
export const TENANT_MODULES = 'tenant-modules';
export const THEMES = 'ui-themes';
export const SLOT_ASSIGNMENTS = 'ui-slot-assignments';
export const VIEWS = 'ui-views';
export const VIEW_TEMPLATES = 'ui-view-templates';
export const UI_ROUTES = 'ui-routes';
// The vault's resources (kn-dev spec p3/05 C11, C15).
export const CREDENTIALS = 'credentials';
export const CREDENTIAL_TYPES = 'credential-types';
export const CREDENTIAL_TESTS = 'credential-tests';
export const PLATFORM_CREDENTIALS = 'platform-credentials';
export const PLATFORM_CREDENTIAL_TESTS = 'platform-credential-tests';
// A vendor connector's self-test (kn-dev spec p10/16 R38): posted, never stored.
export const CONNECTOR_TESTS = 'connector-tests';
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
// Kn-dev spec p8/42 R21: a check or a trial of a step's script; nothing of it is stored.
export const FLOW_SCRIPT_EVALUATIONS = 'flow-script-evaluations';
export const USERS = 'users';
export const FLOW_RUN_JOB_TYPE = 'flow.run';
// Kn-dev spec p6/12: document templates, their image assets and the live preview.
export const DOCUMENT_TEMPLATES = 'document-templates';
export const DOCUMENT_ASSETS = 'document-assets';
export const DOCUMENT_PREVIEWS = 'document-previews';
// Kn-dev spec p6/17: form templates, and the two setup routes that read and draw their PDF.
export const FORM_TEMPLATES = 'form-templates';
export const FORM_INSPECTIONS = 'form-template-inspections';
export const FORM_PREVIEWS = 'form-template-previews';
// Kn-dev spec p8/45: mail templates, the preview of an unsaved one, and what its settings choose from.
export const MESSAGE_TEMPLATES = 'message-templates';
export const MESSAGE_TEMPLATE_PREVIEWS = 'message-template-previews';
export const NOTIFICATION_CATEGORIES = 'notification-categories';
export const NOTIFICATION_CHANNELS = 'notification-channels';
// The modules pages' resources (kn-dev spec p4/09; specs p4/01, p4/03, p4/04, p4/05): the two
// version stores, a tenant's installs, the plan and apply routes, the health check, the dead-letter
// replay, and the config item list a package's rows are read through.
export const MODULE_VERSIONS = 'module-versions';
export const MODULE_VERSIONS_PATH: `/api/${string}` = '/api/module-versions';
export const REGISTRY_VERSIONS_PATH: `/api/${string}` = '/api/admin/module-versions';
export const TENANT_MODULES_PATH: `/api/${string}` = '/api/tenant-modules';
export const TENANT_MODULE_PLANS = 'tenant-module-plans';
export const TENANT_MODULE_PLANS_PATH: `/api/${string}` = '/api/tenant-module-plans';
export const TENANT_MODULE_APPLIES = 'tenant-module-applies';
export const TENANT_MODULE_APPLIES_PATH: `/api/${string}` = '/api/tenant-module-applies';
export const TENANT_MODULE_HEALTH_CHECKS = 'tenant-module-health-checks';
export const TENANT_MODULE_HEALTH_CHECKS_PATH: `/api/${string}` = '/api/tenant-module-health-checks';
export const TENANT_MODULE_DEAD_LETTERS = 'tenant-module-dead-letters';
export const TENANT_MODULE_DEAD_LETTERS_PATH: `/api/${string}` = '/api/tenant-module-dead-letters';
export const TENANT_MODULE_DEAD_LETTER_REPLAYS = 'tenant-module-dead-letter-replays';
export const TENANT_MODULE_DEAD_LETTER_REPLAYS_PATH: `/api/${string}` = '/api/tenant-module-dead-letter-replays';
/** The config items of one type (kn-dev spec p2/19): a package's rows by `filter[provenance]`. */
export const configItemsPath = (type: string): `/api/${string}` =>
  `/api/admin/config/types/${encodeURIComponent(type)}/items`;
/** The files of a module version's package the pages read (specs p4/04, p4/06). */
export const MODULE_ROUTES_FILE = 'module-routes.json';
export const MODULE_SETTINGS_FILE = 'module-settings.json';
// kn-notify's email send and log (kn-dev spec p2/07; the relay page's test send, spec p5/12 C14).
export const EMAIL_MESSAGES = 'email-messages';
export const EMAIL_MESSAGES_PATH: `/api/${string}` = '/api/notify/email-messages';
// Sandboxes (kn-dev spec p6/03 → Routes): the rows, and the three actions on one row.
export const SANDBOXES = 'sandboxes';
export const SANDBOXES_PATH: `/api/${string}` = '/api/admin/sandboxes';
export const SANDBOX_REFRESH_PLANS = 'sandbox-refresh-plans';
export const SANDBOX_REFRESHES = 'sandbox-refreshes';
export const SANDBOX_ARCHIVES = 'sandbox-archives';
/** One sandbox's action route: `refresh-plans`, `refreshes` or `archives`. */
export const sandboxActionPath = (id: string, action: 'refresh-plans' | 'refreshes' | 'archives'): `/api/${string}` =>
  `${SANDBOXES_PATH}/${encodeURIComponent(id)}/${action}`;
// Kn-dev spec p9/13 R16 (p9/12 R6–R14): the provisioning block's reads and its one command.
export const ORG_NODES = 'org-nodes';
export const ORG_NODE_TYPES = 'org-node-types';
export const ORG_NODE_TEMPLATES = 'org-node-templates';
export const ORG_NODE_PROVISIONS = 'org-node-provisions';
// Kn-dev spec p9/07 R20, R34: the invitation block's profile choices and its one command.
export const ASSIGNABLE_PROFILES = 'assignable-profiles';
export const ORG_NODE_INVITATIONS = 'org-node-invitations';
// Kn-dev spec p11/07 R26: how long each report took, for the Reporting page.
export const REPORT_USAGE_PATH: `/api/${string}` = '/api/admin/report-usage';
// The config types whose attributes hold formulas, and the surface each one's are checked for
// (`formula-check.v1`'s `usedBy`, kn-dev spec p8/40 R53). A type without one keeps plain text.
export const FORMULA_SURFACES = {
  'approval-processes': 'approval-condition',
  fields: 'applicable-when',
  lifecycles: 'lifecycle-guard',
  'seal-rules': 'seal-rule',
  'ui-record-actions': 'display-rule',
  'validation-rules': 'validation-rule',
} as const satisfies Readonly<Record<string, FormulaUsedBy>>;
