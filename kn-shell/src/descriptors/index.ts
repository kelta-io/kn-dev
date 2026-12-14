/**
 * The descriptors of the shell's own pages (spec p2/09 → kn-shell), record actions (kn-dev spec
 * p3/12 C2, p6/09 C17, p9/13 R19) and view blocks (kn-dev spec p6/09 C18, p6/12 C30, p2/22, p1/11). `scripts/catalog.mjs` merges them with @kn/ui's and @kn/blocks'
 * catalogs into catalog/components.json; runtime code never imports this directory (S3).
 */
import type { ComponentDescriptor } from '@kn/sdk';
import { accessDeniedDescriptor } from './access-denied.ts';
import { apiTokensDescriptor } from './api-tokens.ts';
import { appConsentsDescriptor } from './app-consents.ts';
import { appHomeDescriptor } from './app-home.ts';
import {
  approvalApproveDescriptor,
  approvalCancelDescriptor,
  approvalRecallDescriptor,
  approvalRejectDescriptor,
  approvalSubmitDescriptor,
} from './approvals.ts';
import { bulkJobCancelDescriptor, bulkJobDownloadDescriptor } from './bulk-jobs.ts';
import { changePasswordDescriptor } from './change-password.ts';
import { deviceApprovalDescriptor, deviceSessionsDescriptor } from './device-sessions.ts';
import { documentsDescriptor } from './documents.ts';
import { favoritesDescriptor } from './favorites.ts';
import { fileInputDescriptor } from './file-input.ts';
import { recentItemsDescriptor } from './recent-items.ts';
import { searchResultsDescriptor } from './search-results.ts';
import { viewDescriptor } from './view.ts';
import { workHereDescriptor } from './work-here.ts';

export const DESCRIPTORS: readonly ComponentDescriptor[] = [
  accessDeniedDescriptor,
  apiTokensDescriptor,
  appConsentsDescriptor,
  deviceSessionsDescriptor,
  deviceApprovalDescriptor,
  appHomeDescriptor,
  approvalApproveDescriptor,
  approvalCancelDescriptor,
  approvalRecallDescriptor,
  approvalRejectDescriptor,
  approvalSubmitDescriptor,
  bulkJobCancelDescriptor,
  bulkJobDownloadDescriptor,
  changePasswordDescriptor,
  documentsDescriptor,
  favoritesDescriptor,
  fileInputDescriptor,
  recentItemsDescriptor,
  searchResultsDescriptor,
  viewDescriptor,
  workHereDescriptor,
];
