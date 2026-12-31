// The page components a route row may name (spec p1/11 → Page components): the shell's own keys
// (`kn.*`, `shell.*`), one lazy chunk per key, each wrapped in `lazyWithReload` (C16). Keys a UI
// bundle exposes (the setup bundle's `core.*` pages, spec p2/09a) come from the bundle map
// instead (`bundleKeys`). A key in neither renders the `unknown-component` placeholder.
import { lazyWithReload } from '../boot/chunk.ts';
import { AccessDeniedRoute } from '../pages/AccessDenied.tsx';
import type { PageComponent, PageLoader, PageRegistry } from './build.tsx';

const page = (importer: () => Promise<PageComponent>): PageLoader => lazyWithReload(importer);

export const PAGE_REGISTRY: PageRegistry = {
  'kn.record-list': page(async () => (await import('../pages/blocks.tsx')).RecordListPage),
  'kn.record-detail': page(async () => (await import('../pages/blocks.tsx')).RecordDetailPage),
  'kn.record-form': page(async () => (await import('../pages/blocks.tsx')).RecordFormPage),
  'kn.report-page': page(async () => (await import('../pages/ReportPage.tsx')).ReportPage),
  'shell.view': page(async () => (await import('../pages/ViewPage.tsx')).ViewPage),
  'shell.app-home': page(async () => (await import('../pages/AppHome.tsx')).AppHome),
  // Already in the main chunk: the `/unauthorized` route and the blocks' Forbidden fallback.
  'shell.access-denied': () => Promise.resolve(AccessDeniedRoute),
  'shell.change-password': page(async () => (await import('../account/ChangePassword.tsx')).ChangePassword),
  'shell.api-tokens': page(async () => (await import('../account/ApiTokens.tsx')).ApiTokens),
  'shell.app-consents': page(async () => (await import('../account/AppConsents.tsx')).AppConsents),
  'shell.device-sessions': page(async () => (await import('../account/DeviceSessions.tsx')).DeviceSessions),
  'shell.device-approval': page(async () => (await import('../account/DeviceSessions.tsx')).DeviceApproval),
  'shell.search-results': page(async () => (await import('../search/SearchResults.tsx')).SearchResults),
};
