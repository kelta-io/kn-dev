/**
 * The blocks the view app does not draw (kn-dev spec p8/08 R9): a closed list, each with its
 * reason. Everything else of `@kn/blocks`' compiled runtime catalog with the `web` renderer and no
 * `bundle: setup` is the view app's catalog (`catalog.ts`). kn-ui-core's
 * `models::tests::only_excluded_blocks_write_or_use_ports` keeps the list honest from the core's
 * side: in a read-only session (kn-dev spec p8/10 R14), a block left in the catalog sends only
 * `GET`s and asks no port. `kn.report-page` and `kn.pivot` are drawn for `show_report` (kn-dev spec
 * p11/03 R6): a read-only session runs the report, the two `POST`s of `host.ts`' `COMPUTATIONS`, and
 * offers nothing that writes. A written view may place neither (kn-mcp's checker).
 */
export const EXCLUDED: Readonly<Record<string, string>> = {
  // A port the View does not offer.
  'kn.upload-button': 'uploads: the View offers no files port',
  'kn.signature-input': 'uploads its ink: the View offers no files or ink port',
  'kn.scan-input': 'the scanner port',
  'kn.map': 'the location port and remote tiles',
  'kn.image': 'remote images: the View allows data: images only',
  'kn.module-route-button': 'module routes',
  // A write or a route.
  'kn.record-form': 'writes records',
  'kn.record-composer': 'writes notes and tasks and uploads files',
  'kn.action-button': 'runs actions that write or navigate',
  'kn.inbox': 'writes /api/notifications and /api/notify/inbox-reads',
  'kn.favorite-toggle': 'writes /api/me/ui-menus',
  'kn.menu-tree': 'writes /api/ui-menus/{id}',
  'kn.home-reports': "writes the person's own setting ui.home.reports",
  'kn.record-reports':
    'opens reports of their own, asks a model the workspace pays for, and reads a list no request named',
  'kn.report': 'a report inside a page is a session of its own; `show_report` draws one',
  'kn.report-ask': 'creates a draft report, and asks a model the workspace pays for',
  'kn.report-builder': 'writes reports',
  'kn.report-schedule': 'writes schedules that send messages',
  'kn.report-schedule-list': "stops messages, and lists who gets a workspace's reports",
  'kn.report-schedule-runs': 'sends, pauses and deletes schedules',
  'kn.media-review': 'moderation writes and private native Files routes',
  // A block that writes by itself, with no view action. `kn.record-detail` and `kn.record-list`
  // are drawn: the View's read-only session (kn-dev spec p8/10 R14, R16; p8/17 R17) turns their
  // writes off, the list reads no list view, and the guard answers any request but a `GET`
  // locally.
  'kn.stage-path': 'moves a record with PATCH',
  'kn.tree': 'reparents records with PATCH',
  // An embedded document.
  'kn.html-document': 'content Kelta does not draw itself',
};

/** The excluded keys, sorted. */
export const EXCLUDED_KEYS: readonly string[] = Object.keys(EXCLUDED).sort();
