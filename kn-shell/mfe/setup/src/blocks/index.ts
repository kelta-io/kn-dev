// The setup views' blocks (specs p2/35, p2/33, p2/19): one entry, so the setup bundle loads them as one
// lazy chunk on those routes only (p2/35 R22). Spec p2/41 turns the setup pages into blocks too: a
// setup screen is a view of blocks.
import { MfaRuleBlock } from '../core/mfaRule.tsx';
import { UserTokensBlock } from '../core/userApiTokens.tsx';
import { Canvas } from './builder/Canvas.tsx';
import { Diagnostics } from './builder/Diagnostics.tsx';
import { Inspector } from './builder/Inspector.tsx';
import { NewView } from './builder/NewView.tsx';
import { Palette } from './builder/Palette.tsx';
import { RecordPageStart } from './builder/RecordPageStart.tsx';
import { ViewBuilder } from './builder/ViewBuilder.tsx';
import { AnalyticsGrants } from './config/AnalyticsGrants.tsx';
import { ConfigDictionary } from './config/ConfigDictionary.tsx';
import { ConfigEditor } from './config/ConfigEditor.tsx';
import { ConfigGit } from './config/ConfigGit.tsx';
import { CredentialEditor } from './config/CredentialEditor.tsx';
import { PlatformCredentials } from './config/PlatformCredentials.tsx';
import { QuotaAction, QuotaColumn, Quotas } from './config/Quotas.tsx';
import { SettingsEditor } from './config/SettingsEditor.tsx';
import { AuditColumn, AuditFilter, SetupAudit } from './config/SetupAudit.tsx';
import { Tenants } from './config/Tenants.tsx';
import { defineBlock } from './define.ts';
import { EmailTestSend } from './notify/EmailTestSend.tsx';
import { OrgNodeInvite } from './org/OrgNodeInvite.tsx';
import { OrgNodeProvision } from './org/OrgNodeProvision.tsx';
import { CollectionHeader } from './pages/collections/CollectionHeader.tsx';
import { CollectionPages } from './pages/collections/CollectionPages.tsx';
import { FieldListEditor } from './pages/collections/FieldListEditor.tsx';
import { ComponentSpec } from './pages/components/ComponentSpec.tsx';
import { DependantsList } from './pages/components/DependantsList.tsx';
import { SetupDirectory } from './pages/hub/SetupDirectory.tsx';
import { SetupStats } from './pages/hub/SetupStats.tsx';
import { ModuleContents } from './pages/modules/ModuleContents.tsx';
import { ModuleHeader } from './pages/modules/ModuleHeader.tsx';
import { ModulePlan } from './pages/modules/ModulePlan.tsx';
import { ModuleResources } from './pages/modules/ModuleResources.tsx';
import { ModuleSettings } from './pages/modules/ModuleSettings.tsx';
import { ModuleVersions } from './pages/modules/ModuleVersions.tsx';
import { Packages } from './pages/packages/Packages.tsx';
import { ProfileHeader } from './pages/profiles/actions.tsx';
import { GrantMatrix } from './pages/profiles/GrantMatrix.tsx';
import { AdminChanges } from './pages/recovery/AdminChanges.tsx';
import { CollectionCards } from './pages/resources/CollectionCards.tsx';
import { SearchSettings } from './pages/search/SearchSettings.tsx';
import { ThemeEditor } from './pages/themes/ThemeEditor.tsx';
import { CollectionBasics } from './pages/wizard/CollectionBasics.tsx';
import { CollectionReview } from './pages/wizard/CollectionReview.tsx';
import { Wizard, WizardStep } from './pages/wizard/Wizard.tsx';
import { Reporting } from './reporting/Reporting.tsx';
import { RouteTargetBlock } from './routes/RouteTarget.tsx';
import { SetupTabs } from './routes/SetupTabs.tsx';
import { Sandboxes } from './sandboxes/Sandboxes.tsx';

export const viewBuilderBlock = defineBlock('kn.view-builder', ViewBuilder);
export const builderPaletteBlock = defineBlock('kn.builder-palette', Palette);
export const builderCanvasBlock = defineBlock('kn.builder-canvas', Canvas);
export const builderInspectorBlock = defineBlock('kn.builder-inspector', Inspector);
export const builderDiagnosticsBlock = defineBlock('kn.builder-diagnostics', Diagnostics);
export const viewNewBlock = defineBlock('kn.view-new', NewView);
export const recordPageStartBlock = defineBlock('kn.record-page-start', RecordPageStart);
export const setupTabsBlock = defineBlock('kn.setup-tabs', SetupTabs);
// Spec p2/33 R33: a route's target, in a record form's view or a config editor's `fieldEditors`.
export const routeTargetBlock = defineBlock('kn.route-target', RouteTargetBlock);
export const configEditorBlock = defineBlock('kn.config-editor', ConfigEditor);
// Kn-dev spec p5/05 C14: a sign-in method's `mfa` rule, in a record form's view or a config editor's `fieldEditors`.
export const mfaRuleBlock = defineBlock('core.auth-methods.mfa-rule', MfaRuleBlock);
export const auditColumnBlock = { ...defineBlock('kn.audit-column', AuditColumn), role: 'cell' as const };
export const auditFilterBlock = defineBlock('kn.audit-filter', AuditFilter);
export const configAuditBlock = defineBlock('kn.config-audit', SetupAudit);
export const configDictionaryBlock = defineBlock('kn.config-dictionary', ConfigDictionary);
export const settingsBlock = defineBlock('kn.settings', SettingsEditor);
export const quotaActionBlock = defineBlock('kn.quota-action', QuotaAction);
export const quotaColumnBlock = { ...defineBlock('kn.quota-column', QuotaColumn), role: 'cell' as const };
export const quotasBlock = defineBlock('kn.quotas', Quotas);
export const tenantsBlock = defineBlock('kn.tenants', Tenants);

// Spec p2/41: the blocks the setup pages became.
export const setupStatsBlock = defineBlock('kn.setup-stats', SetupStats);
export const setupDirectoryBlock = defineBlock('kn.setup-directory', SetupDirectory);
export const wizardBlock = defineBlock('kn.collection-wizard', Wizard);
export const wizardStepBlock = defineBlock('kn.collection-wizard-step', WizardStep);
export const collectionBasicsBlock = defineBlock('kn.collection-basics', CollectionBasics);
export const collectionHeaderBlock = defineBlock('kn.collection-header', CollectionHeader);
export const collectionPagesBlock = defineBlock('kn.collection-pages', CollectionPages);
export const fieldListEditorBlock = defineBlock('kn.field-list-editor', FieldListEditor);
export const grantMatrixBlock = defineBlock('kn.grant-matrix', GrantMatrix);
export const collectionReviewBlock = defineBlock('kn.collection-review', CollectionReview);
export const profileHeaderBlock = defineBlock('kn.profile-header', ProfileHeader);
export const componentSpecBlock = defineBlock('kn.component-spec', ComponentSpec);
export const dependantsListBlock = defineBlock('kn.dependants-list', DependantsList);
export const collectionCardsBlock = defineBlock('kn.collection-cards', CollectionCards);
export const searchSettingsBlock = defineBlock('kn.search-settings', SearchSettings);
export const packagesBlock = defineBlock('kn.packages', Packages);
export const userTokensBlock = defineBlock('kn.user-tokens', UserTokensBlock);
export const adminChangesBlock = defineBlock('kn.admin-changes', AdminChanges);
export const themeEditorBlock = defineBlock('kn.theme-editor', ThemeEditor);

// Spec p3/05: the platform's vault.
export const analyticsGrantsBlock = defineBlock('kn.analytics-grants', AnalyticsGrants);
export const platformCredentialsBlock = defineBlock('kn.platform-credentials', PlatformCredentials);
export const credentialEditorBlock = defineBlock('kn.credential-editor', CredentialEditor);

// Spec p3/15: the git page.
export const configGitBlock = defineBlock('kn.config-git', ConfigGit);

// Spec p6/03: the sandboxes page.
export const sandboxesBlock = defineBlock('kn.sandboxes', Sandboxes);

// Spec p5/12: kn-notify's relay page.
export const emailTestSendBlock = defineBlock('kn.email-test-send', EmailTestSend);

// Kn-dev spec p9/13 R16: the provider console's provisioning block.
export const orgNodeProvisionBlock = defineBlock('core.org-node-provision', OrgNodeProvision);

// Kn-dev spec p9/07 R20, R34: the people directory's invitation block.
export const orgNodeInviteBlock = defineBlock('core.org-node-invite', OrgNodeInvite);

// Spec p4/09: the modules pages.
export const moduleVersionsBlock = defineBlock('kn.module-versions', ModuleVersions);
export const modulePlanBlock = defineBlock('kn.module-plan', ModulePlan);
export const moduleHeaderBlock = defineBlock('kn.module-header', ModuleHeader);
export const moduleContentsBlock = defineBlock('kn.module-contents', ModuleContents);
export const moduleSettingsBlock = defineBlock('kn.module-settings', ModuleSettings);
export const moduleResourcesBlock = defineBlock('kn.module-resources', ModuleResources);

// Kn-dev spec p11/07 R24: the Reporting page.
export const reportingSetupBlock = defineBlock('kn.reporting-setup', Reporting);
