// The page components a route row may name (spec p1/11 → Page components): one lazy chunk per
// key, each wrapped in `lazyWithReload` (C16). A key that is not here renders the
// `unknown-component` placeholder. Module components join this map when module routes land.
import { lazyWithReload } from '../boot/chunk.ts';
import { AccessDeniedRoute } from '../pages/AccessDenied.tsx';
import type { PageComponent, PageLoader, PageRegistry } from './build.tsx';

const page = (importer: () => Promise<PageComponent>): PageLoader => lazyWithReload(importer);

export const PAGE_REGISTRY: PageRegistry = {
  'kn.record-list': page(async () => (await import('../pages/blocks.tsx')).RecordListPage),
  'kn.record-detail': page(async () => (await import('../pages/blocks.tsx')).RecordDetailPage),
  'kn.record-form': page(async () => (await import('../pages/blocks.tsx')).RecordFormPage),
  'shell.app-home': page(async () => (await import('../pages/AppHome.tsx')).AppHome),
  'shell.setup-hub': page(async () => (await import('../pages/SetupHub.tsx')).SetupHub),
  // Already in the main chunk: the router renders it in place for a route the caller may not open.
  'shell.access-denied': () => Promise.resolve(AccessDeniedRoute),
  'shell.change-password': page(async () => (await import('../account/ChangePassword.tsx')).ChangePassword),
  'core.collection-wizard': page(async () => (await import('../core/wizard/CollectionWizard.tsx')).CollectionWizard),
  'core.collection-detail': page(async () => (await import('../core/CollectionDetail.tsx')).CollectionDetail),
  'core.resource-browser': page(async () => (await import('../core/ResourceBrowser.tsx')).ResourceBrowser),
};
