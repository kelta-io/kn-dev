/**
 * The descriptors of the setup bundle's pages and record actions (spec p2/09 → kn-shell). `scripts/catalog.mjs` merges them with @kn/ui's and @kn/blocks'
 * catalogs into catalog/components.json; runtime code never imports this directory (S3).
 */
import type { ComponentDescriptor } from '@kn/sdk';
import {
  builderCanvasDescriptor,
  builderDiagnosticsDescriptor,
  builderInspectorDescriptor,
  builderPaletteDescriptor,
  viewBuilderDescriptor,
  viewNewDescriptor,
} from './builder.ts';
import { collectionDetailDescriptor } from './collection-detail.ts';
import { collectionWizardDescriptor } from './collection-wizard.ts';
import { componentDetailDescriptor } from './component-detail.ts';
import {
  configAuditDescriptor,
  configDictionaryDescriptor,
  configEditorDescriptor,
  quotasDescriptor,
  settingsDescriptor,
  tenantsDescriptor,
} from './config.ts';
import { profileEditorDescriptor } from './profile-editor.ts';
import { resourceBrowserDescriptor } from './resource-browser.ts';
import { routeFormDescriptor, setupTabsDescriptor } from './routes.ts';
import { searchSettingsDescriptor } from './search-settings.ts';
import { setupHubDescriptor } from './setup-hub.ts';
import { usersApiTokensDescriptor } from './users-api-tokens.ts';
import { usersInviteDescriptor } from './users-invite.ts';
import { usersResetPasswordDescriptor } from './users-reset-password.ts';
import { usersSignInLinkDescriptor } from './users-sign-in-link.ts';

export const DESCRIPTORS: readonly ComponentDescriptor[] = [
  builderCanvasDescriptor,
  builderDiagnosticsDescriptor,
  builderInspectorDescriptor,
  builderPaletteDescriptor,
  viewBuilderDescriptor,
  viewNewDescriptor,
  routeFormDescriptor,
  setupTabsDescriptor,
  configAuditDescriptor,
  configDictionaryDescriptor,
  configEditorDescriptor,
  quotasDescriptor,
  settingsDescriptor,
  tenantsDescriptor,
  collectionDetailDescriptor,
  collectionWizardDescriptor,
  componentDetailDescriptor,
  profileEditorDescriptor,
  resourceBrowserDescriptor,
  searchSettingsDescriptor,
  setupHubDescriptor,
  usersApiTokensDescriptor,
  usersSignInLinkDescriptor,
  usersInviteDescriptor,
  usersResetPasswordDescriptor,
];
