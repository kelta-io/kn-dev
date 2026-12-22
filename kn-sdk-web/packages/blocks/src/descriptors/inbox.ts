import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.inbox`: the caller's in-app notifications (kn-dev spec p8/27 R30). */
export const inboxDescriptor: ComponentDescriptor = {
  key: 'kn.inbox',
  displayName: 'Inbox',
  description:
    "The caller's in-app notifications, newest first, unread shown distinctly. A row opens its page and is marked read; Mark all read clears the unread ones shown. Draws nothing where the caller cannot read the inbox.",
  category: 'data',
  icon: 'bell',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Inbox' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      limit: {
        type: 'integer',
        minimum: 1,
        maximum: 20,
        title: 'Row limit',
        description: 'Show only the first rows, with a "View all" link to the inbox page. Without it the list pages.',
        'x-kn-order': 0,
      },
      unreadOnly: {
        type: 'boolean',
        title: 'Unread only',
        description: 'Show only the notifications not yet read.',
        default: false,
        'x-kn-order': 1,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'inbox-block',
    parts: [
      { id: 'inbox-empty', description: 'No notification to show.' },
      { id: 'inbox-mark-all', description: 'Marks every notification shown as read.' },
      { id: 'inbox-more', description: 'Shows the next notifications (without `limit`).' },
      { id: 'inbox-open', description: "A row's button: opens its page and marks it read." },
      { id: 'inbox-row', description: 'A notification: data-key its id, data-unread.' },
      { id: 'inbox-view-all', description: 'With `limit`: the link to the inbox page.' },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [{ keys: 'Tab', action: 'Moves between the rows and the buttons; Enter opens a row.' }],
    notes:
      'A labelled section with an h2 heading; each row is a button. An unread row also reads "Unread" before its title, so it is never marked by colour alone.',
  },
};
