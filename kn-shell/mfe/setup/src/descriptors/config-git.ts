// The git connector's setup block (kn-dev spec p3/15 C15).
import type { SetupDescriptor } from './types.ts';

const routeRef = { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' } as const;

/** `kn.config-git`: the connection, Save to git, the saves and the latest drift run. */
export const configGitDescriptor: SetupDescriptor = {
  authorPermission: 'CUSTOMIZE_APPLICATION',
  key: 'kn.config-git',
  displayName: 'Git',
  description:
    "Edits the git connection's six local settings, saves the configuration to git after a confirm that shows the destination, lists the saves with their pull request links and, for MANAGE_WORKFLOWS readers, shows the latest drift run.",
  category: 'setup',
  icon: 'link',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      scheduledJobRoute: {
        type: 'string',
        title: 'Scheduled job route',
        description:
          "Opens the drift job's scheduled job, with the params collection (scheduled-jobs) and id. Unset: no link.",
        'x-kn-ref': routeRef,
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'config-git',
    parts: [
      { id: 'config-git-allow-public-repository', description: 'The allow-public-repository checkbox.' },
      { id: 'config-git-branch', description: 'The base branch input; empty is the default branch.' },
      { id: 'config-git-branch-prefix', description: 'The save branch prefix input.' },
      { id: 'config-git-connection', description: 'The connection section.' },
      { id: 'config-git-connection-error', description: "The connection form's error (a refused write)." },
      { id: 'config-git-connection-form', description: 'The connection form: the six settings and their save.' },
      { id: 'config-git-connection-notice', description: 'The outcome of the last connection save.' },
      { id: 'config-git-connection-save', description: 'Saves the changed connection settings.' },
      { id: 'config-git-credential', description: 'The credential picker: github-token credentials by name.' },
      {
        id: 'config-git-credential-destination',
        description: "The chosen credential's repository and API base URL.",
      },
      { id: 'config-git-destination', description: 'Where a save goes: repository, base branch, save branch.' },
      { id: 'config-git-drift', description: 'The drift section; absent without MANAGE_WORKFLOWS.' },
      { id: 'config-git-drift-job', description: "The link to the drift job's scheduled job." },
      { id: 'config-git-drift-run', description: "The latest drift run's status, time and counts." },
      { id: 'config-git-environment', description: 'The environment label input.' },
      { id: 'config-git-path', description: "The tree's path input." },
      { id: 'config-git-pull-request', description: "A push's pull request link, opened in a new tab." },
      { id: 'config-git-push-{index}', description: 'A push row, newest first.' },
      { id: 'config-git-push-result', description: "A push's outcome, or its code and message." },
      { id: 'config-git-pushes', description: 'The push list section.' },
      { id: 'config-git-save', description: 'Opens the Save to git confirm.' },
      { id: 'config-git-save-cancel', description: 'Closes the confirm without saving.' },
      { id: 'config-git-save-confirm', description: 'Posts one config-git-pushes; disabled while pending.' },
      { id: 'config-git-save-dialog', description: 'The Save to git confirm.' },
      { id: 'config-git-save-error', description: 'Why a save was refused.' },
      { id: 'config-git-save-notice', description: 'Says the save was queued.' },
      { id: 'config-git-save-target', description: "The confirm's destination: repository, base and save branch." },
      { id: 'config-git-title', description: "The save's optional title input." },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the settings, the save actions, the push rows and their links.' },
      { keys: 'Escape', action: 'Closes the Save to git confirm.' },
    ],
    notes:
      'Every control is labelled with its hint; a refused value is announced at its control; the confirm names the destination as text; a pull request link opens in a new tab.',
  },
};
