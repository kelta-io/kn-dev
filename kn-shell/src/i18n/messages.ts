// English messages of the shell's own pages (spec p1/11 C15: strings are message keys), and every
// message the app renders: the catalog's, the blocks', sign-in's and boot's, then these. A bundle
// adds its own at run time (`messageCatalog`, spec p2/09a). A plural message is chosen with
// `Intl.PluralRules` from `count`.
import { blocksMessages } from '@kn/blocks';
import { createTranslate, type Messages, uiMessages } from '@kn/ui';
import { authMessages } from '../auth/messages.ts';
import { bootMessages } from '../boot/messages.ts';

export const shellMessages = {
  'shell.hierarchy.selectScope': 'Select a hierarchy record to view its records.',
  'shell.hierarchy.selected': 'Selected record',
  'shell.hierarchy.name': 'Hierarchy',
  'shell.hierarchy.missing': 'No tree is set up for this app yet.',
  'shell.hierarchy.select': 'Select a record to see its details.',
  'shell.hierarchy.open': 'Open full record',
  'shell.hierarchy.loadError': 'Could not load the directory.',
  'app.name': 'Kelta',
  'shell.documentTitle': '{page} · {workspace}',
  'shell.skip.content': 'Skip to content',
  'shell.skip.navigation': 'Skip to navigation',
  'shell.nav.objects': 'Object navigation',
  'shell.nav.menu': 'Menu',
  'shell.nav.collapse': 'Collapse menu',
  'shell.nav.expand': 'Expand menu',
  'shell.nav.switcher': 'Switch app',
  'shell.new.label': 'New',
  'shell.bell.label': 'Notifications',
  'shell.bell.unread': 'Notifications, {count} unread',
  'shell.menu.profile': 'My profile',
  'shell.profile.title': 'My profile',
  'shell.profile.firstName': 'First name',
  'shell.profile.lastName': 'Last name',
  'shell.profile.email': 'Email',
  'shell.profile.locale': 'Language and region',
  'shell.profile.timezone': 'Time zone',
  'shell.profile.default': 'Workspace default',
  'shell.profile.save': 'Save',
  'shell.profile.saved': 'Profile saved.',
  'shell.profile.failed': 'Your profile could not be saved. Try again.',
  'shell.profile.refused': 'You cannot change that.',
  'shell.profile.managed': 'Your name is managed by your organization.',
  'shell.palette.open': 'Search pages',
  'shell.palette.title': 'Search',
  'shell.palette.input': 'Search pages and records',
  'shell.palette.results': 'Results',
  'shell.palette.empty': 'Nothing found',
  'shell.palette.source.pages': 'Pages',
  'shell.palette.source.menu': 'Menu',
  'shell.palette.source.favorites': 'Favorites',
  'shell.palette.reports': 'Reports',
  'shell.palette.reportsFailed': 'Reports could not be searched.',
  'shell.palette.searchFailed': 'Records could not be searched. Try again.',
  'shell.palette.allResults': 'All results for “{text}”',
  'shell.search.title': 'Search',
  'shell.search.input': 'Search records',
  'shell.search.prompt': 'Type to search every collection you can read.',
  'shell.search.failed': 'Records could not be searched',
  'shell.search.none': 'No results',
  'shell.error.title': 'This page could not be shown',
  'shell.impersonation.banner': 'Acting as {user}, for {actor}.',
  'shell.impersonation.bannerTimed': 'Acting as {user}, for {minutes} min, by {actor}.',
  'shell.impersonation.end': 'End',
  'shell.menu.impersonate': 'Act as a user…',
  'shell.impersonation.startTitle': 'Act as a user',
  'shell.impersonation.userEmail': 'Their email',
  'shell.impersonation.reason': 'Reason',
  'shell.impersonation.reasonHint': 'Why you need to act as them, 10 to 500 characters. It is kept in the audit trail.',
  'shell.impersonation.mode': 'Access',
  'shell.impersonation.modeReadOnly': 'Read only',
  'shell.impersonation.modeReadWrite': 'Read and change',
  'shell.impersonation.start': 'Start',
  'shell.impersonation.userNotFound': 'No single user has that email.',
  'shell.impersonation.disabled': 'Acting as a user is turned off for this workspace.',
  'shell.impersonation.notPermitted': 'You may not act as users.',
  'shell.impersonation.modeNotAllowed': 'That kind of access is not allowed for this workspace.',
  'shell.impersonation.targetInvalid': 'You may not act as that user.',
  'shell.impersonation.refused': 'It was refused.',
  'shell.impersonation.failed': 'It could not be started. Try again.',
  'shell.impersonation.readOnly': 'Read only.',
  'shell.impersonation.readWrite': 'Changes are made as this user.',
  'shell.safeMode.banner': 'Safe mode: these admin screens are the packaged defaults, not your changes.',
  'shell.managedByGit.warn':
    "This workspace's configuration is managed in git. A change made here is drift: pull it into the repository, or the next apply removes it.",
  'shell.managedByGit.block':
    "This workspace's configuration is managed in git and is read-only here. Change it in the repository: its config workflow applies each merge.",
  'shell.safeMode.exit': 'Exit safe mode',
  'shell.safeMode.open': 'Open safe mode',
  'shell.setupFrame.navigation': 'Setup',

  'shell.login.title': 'Sign in to {workspace}',

  'shell.chooser.title': 'Choose a workspace',
  'shell.chooser.description': 'Open a workspace you used before, or enter its name.',
  'shell.chooser.recent': 'Recent workspaces',
  'shell.chooser.slug': 'Workspace',
  'shell.chooser.slugHint': 'The name in your workspace address, such as acme-co.',
  'shell.chooser.go': 'Go to workspace',
  'shell.workspace.signedIn': 'Signed in',
  'shell.workspace.slugAndUsers': '{slug} · {users}',
  'shell.workspace.notFound': 'Workspace not found: {slug}',
  'shell.workspace.unavailable': 'The workspace could not be checked. Try again.',
  'shell.workspace.invalid': 'A workspace name has 3 to 63 lower-case letters, digits and hyphens.',
  'shell.workspace.checking': 'Checking the workspace…',
  'shell.workspace.forget': 'Forget',
  'shell.workspace.forgetNamed': 'Forget {name}',
  'shell.workspaceUnavailable.description': 'This workspace does not exist or is not active.',

  'shell.switcher.title': 'Switch workspace',
  'shell.switcher.none': 'No other workspace is remembered in this browser.',
  'shell.switcher.all': 'All workspaces',

  'shell.menu.switchWorkspace': 'Switch workspace',
  'shell.menu.whereYouWork': 'Where you work',
  'shell.menu.assignment': '{node} · {profile}',
  'shell.assignment.invalid': 'You can no longer work there. Nothing changed.',
  'shell.assignment.failed': 'Could not switch where you work. Try again.',
  'shell.assignment.all': 'All places…',
  'shell.assignment.dialogTitle': 'All places you work',
  'shell.assignment.row': '{node} — {type} — {profile}',
  'shell.assignment.filter': 'Find a place',
  'shell.assignment.none': 'No place matches.',
  'shell.org.workHere': 'Work here',
  'shell.org.workHereTitle': 'Work here as',
  'shell.menu.changePassword': 'Change password',
  'shell.menu.apiTokens': 'API tokens',
  'shell.menu.setup': 'Setup',
  'shell.menu.backToApp': 'Back to app',
  'shell.menu.theme': 'Theme',
  'shell.theme.light': 'Light',
  'shell.theme.dark': 'Dark',
  'shell.theme.system': 'System',
  'shell.menu.density': 'Density',
  'shell.density.compact': 'Compact',
  'shell.density.normal': 'Normal',
  'shell.density.comfortable': 'Comfortable',

  'shell.denied.title': 'Access Denied',
  'shell.denied.description': 'You do not have permission to open this page.',
  'shell.denied.dashboard': 'Go to Dashboard',
  'shell.denied.back': 'Go Back',
  'shell.denied.chooseWhere': 'Choose where to work',

  'shell.notFound.page': 'Page not found',
  'shell.notFound.record': 'Record not found',
  'shell.notFound.collection': 'Collection not found',
  'shell.notFound.description': 'It may have been deleted, or the address is wrong.',
  'shell.notFound.pageDescription': 'The address is wrong, or you do not have access to this page.',

  'shell.bundle.title': 'This part of Kelta could not be loaded.',
  'shell.bundle.retry': 'Retry',
  'shell.bundle.home': 'Go to the home page',
  'shell.notFound.home': 'Go to the home page',
  'shell.slot.unknown': "This item names the component '{key}', which this version does not have.",
  'shell.slot.failed': 'This item could not be shown.',
  'shell.unknown.title': 'This page is not available',
  'shell.unknown.detail': "The route {route} names the page component '{key}', which this version does not have.",
  'shell.misconfigured.title': 'This page is misconfigured',
  'shell.misconfigured.detail': 'The route {route} has parameters this page cannot use.',

  'shell.home.title': 'Home',

  'shell.password.title': 'Change password',
  'shell.password.description': 'You stay signed in on this device after the change.',
  'shell.password.currentPassword': 'Current password',
  'shell.password.newPassword': 'New password',
  'shell.password.confirmPassword': 'Confirm new password',
  'shell.password.save': 'Change password',
  'shell.password.changed': 'Password changed',
  'shell.password.required': 'Enter a password.',
  'shell.password.mismatch': 'The passwords do not match.',
  'shell.password.failed': 'The password was not changed',
  'shell.password.unavailable': 'The sign-in service could not be reached. Try again.',

  'shell.account.email.label': 'Email',
  'shell.account.email.verified': 'Verified',
  'shell.account.email.notVerified': 'Not verified',
  'shell.account.email.send': 'Send verification email',
  'shell.account.email.sent': 'Check your inbox',
  'shell.account.email.failed': 'The verification email was not sent',
  'shell.account.email.unavailable': 'The sign-in service could not be reached. Try again.',

  'shell.fileInput.tooLarge': 'The file exceeds the limit of {limit} bytes.',
  'shell.fileInput.reading': 'Reading the file…',
  'shell.fileInput.chosen': 'Chosen: {name}',
  'shell.fileInput.choose': 'Choose a file',
  'shell.fileInput.capture': 'Capture',

  'shell.documents.title': 'Documents',
  'shell.documents.empty': 'No document has been generated for this record.',
  'shell.documents.failed': 'The documents could not be read',
  'shell.documents.generate': 'Generate PDF',
  'shell.documents.generating': 'Generating…',
  'shell.documents.generated': 'Document generated',
  'shell.documents.generateFailed': 'The document was not generated',
  'shell.documents.pick': 'Choose a template',
  'shell.documents.meta': '{template} · {pages} · {when}',
  'shell.documents.pages': { one: '{count} page', other: '{count} pages' },
  'shell.documents.by': 'By {user}',
  'shell.documents.open': 'View {name}',
  'shell.documents.page': 'Page {number} of {count}',
  'shell.documents.pageAlt': 'Page {number}',
  'shell.documents.previous': 'Previous page',
  'shell.documents.next': 'Next page',
  'shell.documents.noPages': 'This document has no page images. Download it to read it.',
  'shell.documents.pageFailed': 'The page could not be shown',
  'shell.documents.download': 'Download',
  'shell.documents.downloadFailed': 'The document was not downloaded',
  'shell.documents.delete': 'Delete',
  'shell.documents.deleteTitle': 'Delete {name}?',
  'shell.documents.deleteDescription': 'The PDF and its page images are deleted. This cannot be undone.',
  'shell.documents.deleted': 'Document deleted',
} as const satisfies Messages;

/** Every message the app renders; later sources win on a shared key. */
export const MESSAGES: Messages = {
  ...uiMessages,
  ...blocksMessages,
  ...authMessages,
  ...bootMessages,
  ...shellMessages,
};

/**
 * The catalog the app's `I18nProvider` reads: `MESSAGES`, plus what bundles add, plus the data
 * catalog (`GET /api/ui/messages`, kn-dev spec p2/41 → Copy). `@kn/ui`'s translate reads a key when
 * it is called, so a message added before its first use is found. `add` never overwrites a key;
 * `replace` does, since a data catalog is the tenant's copy and wins over a bundle's defaults.
 */
export function createMessageCatalog(base: Messages = MESSAGES): {
  readonly messages: Messages;
  add(messages: Messages): void;
  replace(messages: Messages): void;
  /** Called after every `add` or `replace` (the shared core's copy follows the catalog). */
  subscribe(listener: () => void): () => void;
} {
  const messages: Record<string, Messages[string]> = { ...base };
  const listeners = new Set<() => void>();
  const changed = (): void => {
    for (const listener of [...listeners]) listener();
  };
  return {
    messages,
    add: (more) => {
      for (const [key, message] of Object.entries(more)) {
        if (!Object.hasOwn(messages, key)) {
          messages[key] = message;
        }
      }
      changed();
    },
    replace: (more) => {
      for (const [key, message] of Object.entries(more)) {
        messages[key] = message;
      }
      changed();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
  };
}

/**
 * A view's `$message` resolver over a catalog (kn-dev spec p2/41 → Copy → In a view): the text of
 * `key` with its `{placeholders}` filled, or undefined for a key the catalog lacks, which the view
 * runtime renders as the key, visibly. An unknown placeholder stays as written. Text, never HTML.
 */
export function messageResolver(
  messages: Messages,
  locale = 'en',
): (key: string, values: Readonly<Record<string, unknown>>) => string | undefined {
  const translate = createTranslate(messages, locale);
  return (key, values) => {
    if (!Object.hasOwn(messages, key)) {
      return undefined;
    }
    const vars: Record<string, string | number> = {};
    for (const [name, value] of Object.entries(values)) {
      if (typeof value === 'number') {
        vars[name] = value;
      } else if (typeof value === 'string' || typeof value === 'boolean') {
        vars[name] = String(value);
      }
    }
    return translate(key, vars);
  };
}
