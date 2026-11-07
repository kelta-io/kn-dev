/**
 * The descriptors of the shell's own pages (spec p2/09 → kn-shell). `scripts/catalog.mjs` merges them with @kn/ui's and @kn/blocks'
 * catalogs into catalog/components.json; runtime code never imports this directory (S3).
 */
import type { ComponentDescriptor } from '@kn/sdk';
import { accessDeniedDescriptor } from './access-denied.ts';
import { apiTokensDescriptor } from './api-tokens.ts';
import { appHomeDescriptor } from './app-home.ts';
import { changePasswordDescriptor } from './change-password.ts';
import { searchResultsDescriptor } from './search-results.ts';
import { viewDescriptor } from './view.ts';

export const DESCRIPTORS: readonly ComponentDescriptor[] = [
  accessDeniedDescriptor,
  apiTokensDescriptor,
  appHomeDescriptor,
  changePasswordDescriptor,
  searchResultsDescriptor,
  viewDescriptor,
];
