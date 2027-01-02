/**
 * The descriptors of the setup bundle's blocks and record actions (spec p2/09 → kn-shell). `scripts/catalog.mjs` merges them with @kn/ui's and @kn/blocks'
 * catalogs into catalog/components.json; runtime code never imports this directory (S3).
 */

import type { ComponentDescriptor } from '@kn/sdk';
import { analyticsGrantsDescriptor } from './analytics.ts';
import { authMethodsMfaRuleDescriptor } from './auth-methods-mfa-rule.ts';
import {
  builderCanvasDescriptor,
  builderDiagnosticsDescriptor,
  builderInspectorDescriptor,
  builderPaletteDescriptor,
  recordPageStartDescriptor,
  viewBuilderDescriptor,
  viewNewDescriptor,
} from './builder.ts';
import { CHROME_DESCRIPTORS } from './chrome.ts';
import {
  auditColumnDescriptor,
  auditFilterDescriptor,
  configAuditDescriptor,
  configDictionaryDescriptor,
  configEditorDescriptor,
  quotaActionDescriptor,
  quotaColumnDescriptor,
  quotasDescriptor,
  settingsDescriptor,
  tenantsDescriptor,
} from './config.ts';
import { configGitDescriptor } from './config-git.ts';
import { connectedAppsGrantsDescriptor, connectedAppsSecretsDescriptor } from './connected-apps.ts';
import {
  connectorTestDescriptor,
  credentialEditorDescriptor,
  credentialsTestDescriptor,
  platformCredentialsDescriptor,
} from './credentials.ts';
import { documentTemplateEditorDescriptor, documentTemplateNewDescriptor } from './documents.ts';
import { fieldsDisplayDescriptor } from './fields-display.ts';
import { flowDesignerDescriptor, flowRunDescriptor, jobRunsDescriptor } from './flows.ts';
import { formTemplateEditorDescriptor } from './form-templates.ts';
import { globalPicklistsValuesDescriptor } from './global-picklists-values.ts';
import { messageTemplateEditorDescriptor, messageTemplateNewDescriptor } from './mail.ts';
import {
  deadLetterDiscardDescriptor,
  deadLetterReplayDescriptor,
  moduleContentsDescriptor,
  moduleHeaderDescriptor,
  modulePlanDescriptor,
  moduleResourcesDescriptor,
  moduleSettingsDescriptor,
  moduleVersionsDescriptor,
} from './modules.ts';
import { emailTestSendDescriptor } from './notify.ts';
import { orgNodeInviteDescriptor, orgNodeProvisionDescriptor } from './org.ts';
import {
  adminChangesDescriptor,
  collectionBasicsDescriptor,
  collectionCardsDescriptor,
  collectionHeaderDescriptor,
  collectionPagesDescriptor,
  collectionReviewDescriptor,
  collectionsCreateDescriptor,
  collectionsDeleteDescriptor,
  componentSpecDescriptor,
  dependantsListDescriptor,
  fieldListEditorDescriptor,
  grantMatrixDescriptor,
  packagesDescriptor,
  profileHeaderDescriptor,
  profilesCopyDescriptor,
  profilesEditDescriptor,
  searchSettingsDescriptor,
  setupDirectoryDescriptor,
  setupStatsDescriptor,
  themeEditorDescriptor,
  userTokensDescriptor,
  wizardDescriptor,
  wizardStepDescriptor,
} from './pages.ts';
import { reportingSetupDescriptor } from './reporting.ts';
import { routeTargetDescriptor, setupTabsDescriptor } from './routes.ts';
import { sandboxesDescriptor } from './sandboxes.ts';
import { usersApiTokensDescriptor } from './users-api-tokens.ts';
import { usersInviteDescriptor } from './users-invite.ts';
import { usersMfaDescriptor } from './users-mfa.ts';
import { usersResetPasswordDescriptor } from './users-reset-password.ts';
import { usersSessionsDescriptor, usersSignOutEverywhereDescriptor } from './users-sessions.ts';
import { usersSignInLinkDescriptor } from './users-sign-in-link.ts';
import { usersUnlockDescriptor } from './users-unlock.ts';
import { usersVerifyEmailDescriptor } from './users-verify-email.ts';

export const DESCRIPTORS: readonly ComponentDescriptor[] = [
  ...CHROME_DESCRIPTORS,
  builderCanvasDescriptor,
  builderDiagnosticsDescriptor,
  builderInspectorDescriptor,
  builderPaletteDescriptor,
  viewBuilderDescriptor,
  viewNewDescriptor,
  recordPageStartDescriptor,
  routeTargetDescriptor,
  setupTabsDescriptor,
  auditColumnDescriptor,
  auditFilterDescriptor,
  configAuditDescriptor,
  configDictionaryDescriptor,
  configEditorDescriptor,
  authMethodsMfaRuleDescriptor,
  fieldsDisplayDescriptor,
  globalPicklistsValuesDescriptor,
  quotaActionDescriptor,
  quotaColumnDescriptor,
  quotasDescriptor,
  settingsDescriptor,
  tenantsDescriptor,
  usersApiTokensDescriptor,
  usersSignInLinkDescriptor,
  usersInviteDescriptor,
  usersResetPasswordDescriptor,
  usersVerifyEmailDescriptor,
  usersUnlockDescriptor,
  usersMfaDescriptor,
  usersSessionsDescriptor,
  usersSignOutEverywhereDescriptor,
  // Spec p5/08: the connected-app record actions.
  connectedAppsSecretsDescriptor,
  connectedAppsGrantsDescriptor,
  // Spec p2/41: the setup pages as blocks and record actions.
  setupStatsDescriptor,
  setupDirectoryDescriptor,
  wizardDescriptor,
  wizardStepDescriptor,
  collectionBasicsDescriptor,
  collectionHeaderDescriptor,
  collectionPagesDescriptor,
  fieldListEditorDescriptor,
  grantMatrixDescriptor,
  collectionReviewDescriptor,
  profileHeaderDescriptor,
  componentSpecDescriptor,
  dependantsListDescriptor,
  collectionCardsDescriptor,
  searchSettingsDescriptor,
  packagesDescriptor,
  userTokensDescriptor,
  adminChangesDescriptor,
  themeEditorDescriptor,
  collectionsCreateDescriptor,
  collectionsDeleteDescriptor,
  profilesEditDescriptor,
  profilesCopyDescriptor,
  // Spec p3/05: the vault's pages.
  credentialsTestDescriptor,
  connectorTestDescriptor,
  analyticsGrantsDescriptor,
  platformCredentialsDescriptor,
  credentialEditorDescriptor,
  // Spec p3/15: the git page.
  configGitDescriptor,
  emailTestSendDescriptor,
  orgNodeProvisionDescriptor,
  orgNodeInviteDescriptor,
  // Spec p6/03: the sandboxes page.
  sandboxesDescriptor,
  // Spec p3/13: the flow designer.
  flowDesignerDescriptor,
  flowRunDescriptor,
  jobRunsDescriptor,
  // Spec p6/12: the document template editor.
  documentTemplateEditorDescriptor,
  documentTemplateNewDescriptor,
  // Spec p6/17: the form template editor.
  formTemplateEditorDescriptor,
  // Spec p8/45: the mail template editor.
  messageTemplateEditorDescriptor,
  messageTemplateNewDescriptor,
  // Spec p4/09: the modules pages.
  moduleVersionsDescriptor,
  modulePlanDescriptor,
  moduleHeaderDescriptor,
  moduleContentsDescriptor,
  moduleSettingsDescriptor,
  moduleResourcesDescriptor,
  deadLetterReplayDescriptor,
  deadLetterDiscardDescriptor,
  // Spec p11/07: the Reporting page.
  reportingSetupDescriptor,
];
