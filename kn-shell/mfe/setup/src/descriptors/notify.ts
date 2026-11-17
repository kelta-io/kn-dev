// kn-notify's relay page block (kn-dev spec p5/12 C14).
import type { SetupDescriptor } from './types.ts';

/** `kn.email-test-send`: one test send of a template, read until delivered or failed. */
export const emailTestSendDescriptor: SetupDescriptor = {
  authorPermission: 'CUSTOMIZE_APPLICATION',
  key: 'kn.email-test-send',
  displayName: 'Email test send',
  description:
    "Sends one message of a template to a recipient (the caller's email by default) through POST /api/notify/email-messages, then reads it once a second for at most 30 seconds and shows its status, the relay that carried it and the code of its last error. Without SEND_EMAIL there is no Send button; without VIEW_EMAIL_LOG it shows queued and reads nothing.",
  category: 'setup',
  icon: 'mail',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      templateKey: {
        type: 'string',
        title: 'Template',
        description: 'The message-templates key the test sends. Unset: notify.relay_test.',
        default: 'notify.relay_test',
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'email-test-send',
    parts: [
      { id: 'email-test-send-button', description: 'Sends the test message; absent without SEND_EMAIL.' },
      { id: 'email-test-send-code', description: "The code that starts the message's last error." },
      { id: 'email-test-send-recipient', description: "The recipient input; the caller's email by default." },
      { id: 'email-test-send-status', description: "The live region: the message's status and relay." },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves to the recipient input and the Send button.' }],
    notes:
      'The recipient input is labelled; the outcome is announced in a polite status region; no rendered message content is shown.',
  },
};
