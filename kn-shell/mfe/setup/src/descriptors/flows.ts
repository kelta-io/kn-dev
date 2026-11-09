// The flow designer's setup blocks (kn-dev spec p3/13 C2, §7): the designer, the run screen and a
// scheduled job's runs.
import type { SetupDescriptor } from './types.ts';

const routeRef = { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' } as const;

const COMMON: Pick<
  SetupDescriptor,
  'authorPermission' | 'category' | 'version' | 'placements' | 'codeExport' | 'events' | 'slots'
> = {
  authorPermission: 'MANAGE_WORKFLOWS',
  category: 'setup',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  events: [],
  slots: [],
};

const part = (id: string, description: string) => ({ id, description });

/** `kn.flow-designer`: one flow's draft: canvas, forms, settings, JSON, runs and history. */
export const flowDesignerDescriptor: SetupDescriptor = {
  ...COMMON,
  key: 'kn.flow-designer',
  displayName: 'Flow designer',
  description:
    "Edits one flow in place: its states on a canvas with an outline and a keyboard path for every action, each step's form from its tool's catalog entry, the trigger and settings, the definition as JSON, the flow's runs and versions; saves with If-Match and shows each refusal at its state and field. In mode new, creates an inactive flow.",
  icon: 'workflow',
  propsSchema: {
    type: 'object',
    properties: {
      flow: {
        type: 'string',
        title: 'Flow',
        description: "The flow's id; empty with mode new.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      mode: {
        type: 'string',
        title: 'Mode',
        description: '`new` shows the create form.',
        enum: ['edit', 'new'],
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      listRoute: {
        type: 'string',
        title: 'Flow list route',
        description: 'Opened after a delete and by Cancel on the create form.',
        'x-kn-ref': routeRef,
        'x-kn-order': 2,
      },
      flowRoute: {
        type: 'string',
        title: 'Flow route',
        description: 'Opens a flow, with the param id: after create and copy.',
        'x-kn-ref': routeRef,
        'x-kn-order': 3,
      },
      runRoute: {
        type: 'string',
        title: 'Run route',
        description: 'Opens a run, with the param id: after a test run and from the Runs tab.',
        'x-kn-ref': routeRef,
        'x-kn-order': 4,
      },
      runsRoute: {
        type: 'string',
        title: 'Run monitor route',
        description: 'The run monitor, the list route of the Runs tab.',
        'x-kn-ref': routeRef,
        'x-kn-order': 5,
      },
      scheduledJobRoute: {
        type: 'string',
        title: 'Scheduled job route',
        description: "Edits one of the flow's schedules, with the param id.",
        'x-kn-ref': routeRef,
        'x-kn-order': 6,
      },
    },
    required: ['flowRoute'],
    additionalProperties: false,
  },
  testIds: {
    root: 'flow-designer',
    parts: [
      part('flow-designer-save', 'Saves the changed attributes with If-Match; disabled without changes.'),
      part('flow-designer-test', 'Opens the test dialog; disabled while the draft has unsaved changes.'),
      part(
        'flow-designer-active',
        'The Active switch: writes active alone; disabled while the draft has unsaved changes.',
      ),
      part('flow-designer-dirty', 'Shown while the draft differs from the saved version.'),
      part('flow-designer-more', 'Opens the More menu.'),
      part('flow-designer-copy', 'More menu: copies the flow, inactive, under a new name.'),
      part('flow-designer-delete', 'More menu: deletes the flow after a confirmation.'),
      part('flow-designer-tab-{tab}', 'A tab: design, settings, json, runs or history.'),
      part('flow-palette', 'The palette: state types and tools by category.'),
      part('flow-palette-state-{type}', 'Adds a state of the type after the selected one.'),
      part('flow-palette-tool-{key}', 'Adds a task of the tool after the selected state.'),
      part('flow-canvas', "The machine's canvas."),
      part('flow-node-{state}', 'A state on a canvas, with data-start, data-problem and data-status.'),
      part('flow-breadcrumb', 'The machines from the definition down to the one shown.'),
      part('flow-outline', "The machine's states."),
      part('flow-outline-{state}', 'Selects the state.'),
      part('flow-inspector', "The selected state's form."),
      part('flow-state-name', "The state's name; Enter renames it and every transition to it."),
      part('flow-state-set-start', "Makes the state its machine's start."),
      part('flow-state-delete', 'Deletes the state after a confirmation; disabled on the start.'),
      part('flow-state-next', 'The state that follows, or the end.'),
      part('flow-param-mode-{pointer}', 'Switches a parameter between a value and a path from the run.'),
      part('flow-problems', "The refused save's problems."),
      part('flow-problem', 'One problem, with data-code and data-state; selects its state.'),
      part('flow-json', 'The definition as JSON.'),
      part('flow-json-apply', "Replaces the draft's definition with the parsed JSON."),
      part('flow-conflict', 'The stale-save dialog.'),
      part('flow-conflict-load', 'Loads the saved version, dropping the draft.'),
      part('flow-conflict-overwrite', 'Saves the draft over the newer version.'),
      part('flow-draft-restore', 'Offers back the draft kept in the tab.'),
      part('flow-confirm', 'Confirms deleting states, naming the states that lead to them.'),
      part('flow-new', 'The create form (mode new).'),
      part('flow-new-create', 'Creates the flow.'),
      part('flow-settings', 'The Settings tab.'),
      part('flow-input-schema', 'The input schema table.'),
      part('flow-schedules', "The flow's schedules."),
      part('flow-schedule-add', 'Opens the schedule form.'),
      part('flow-schedule-save', 'Posts the schedule.'),
      part('flow-schedule', 'One schedule, with data-id.'),
      part('flow-test-dialog', 'The test dialog.'),
      part('flow-test-run', 'Starts a test run of the saved version and opens it.'),
      part('flow-designer-error', 'A refused copy, delete or reload.'),
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the header, the palette, the outline, the canvas nodes and the form.' },
      { keys: 'Enter', action: 'On a palette entry: adds that state after the selected one. On a node: selects it.' },
      { keys: 'Arrow keys', action: 'Move the focused node (Shift: further).' },
      { keys: 'Delete', action: 'Deletes the focused node after a confirmation.' },
      { keys: 'Ctrl/Cmd+Z', action: 'Undoes the last change of the draft; Shift+Z or Y redoes it.' },
      { keys: 'Ctrl/Cmd+C, Ctrl/Cmd+V', action: 'Copies the selected state and pastes it with a free name.' },
      { keys: 'Ctrl/Cmd+S', action: 'Saves.' },
    ],
    notes:
      'Nothing needs dragging (WCAG 2.2 SC 2.5.7): every state is reached from the outline and every transition is a select. Nodes are buttons named by state and type; problems are listed as buttons that select their state.',
  },
};

/** `kn.flow-run`: one run, its pinned version on a canvas, its steps and snapshots. */
export const flowRunDescriptor: SetupDescriptor = {
  ...COMMON,
  key: 'kn.flow-run',
  displayName: 'Flow run',
  description:
    "Shows one flow run: its status, actor and times, the version it pinned on a read-only canvas with each state's latest step status, every step attempt with its snapshots, and Cancel or Retry by status. Reads again while the run is not final.",
  icon: 'activity',
  propsSchema: {
    type: 'object',
    properties: {
      run: {
        type: 'string',
        title: 'Run',
        description: "The run's id.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      flowRoute: {
        type: 'string',
        title: 'Flow route',
        description: "Opens the run's flow, with the param id.",
        'x-kn-ref': routeRef,
        'x-kn-order': 1,
      },
      runRoute: {
        type: 'string',
        title: 'Run route',
        description: 'Opens another run (a retry, a parent or a child), with the param id.',
        'x-kn-ref': routeRef,
        'x-kn-order': 2,
      },
      pollSeconds: {
        type: 'integer',
        title: 'Poll seconds',
        description: 'How often a run that is not final is read again.',
        minimum: 1,
        maximum: 60,
        default: 2,
        'x-kn-order': 3,
      },
    },
    required: ['run'],
    additionalProperties: false,
  },
  testIds: {
    root: 'flow-run',
    parts: [
      part('flow-run-canvas', 'The pinned version, read-only.'),
      part('flow-run-version-missing', 'Replaces the canvas when the version cannot be read.'),
      part('flow-run-steps', 'The steps table.'),
      part('flow-run-step', 'One attempt, with data-state, data-attempt and data-status; opens its snapshots.'),
      part('flow-run-step-input', "The opened step's input."),
      part('flow-run-step-output', "The opened step's output."),
      part('flow-run-step-error', "The opened step's error."),
      part('flow-run-cancel', 'Cancels a queued, running or waiting run.'),
      part('flow-run-retry', 'Opens the retry menu of a failed or cancelled run.'),
      part('flow-run-retry-full', 'Retries from the start and opens the new run.'),
      part('flow-run-retry-from-failure', 'Retries from the failed state and opens the new run.'),
      part('flow-run-refusal', 'Why a cancel or retry was refused.'),
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the actions, the links and the step rows.' },
      { keys: 'Enter', action: 'On a step row: opens its snapshots.' },
    ],
    notes:
      'The status is text, not only colour; the canvas is read-only and the steps table carries the same information.',
  },
};

/** `kn.job-runs`: one scheduled job's runs and Run now. */
export const jobRunsDescriptor: SetupDescriptor = {
  ...COMMON,
  key: 'kn.job-runs',
  displayName: 'Job runs',
  description:
    "Lists one scheduled job's runs, newest first, with status, trigger, times and error, reads them again while one is not final, and offers Run now.",
  icon: 'list',
  propsSchema: {
    type: 'object',
    properties: {
      scheduledJob: {
        type: 'string',
        title: 'Scheduled job',
        description: "The scheduled job's id.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      runNow: { type: 'boolean', title: 'Run now', description: 'Offers Run now.', default: true, 'x-kn-order': 1 },
      pageSize: {
        type: 'integer',
        title: 'Page size',
        description: 'How many runs are listed.',
        minimum: 1,
        maximum: 100,
        default: 10,
        'x-kn-order': 2,
      },
      pollSeconds: {
        type: 'integer',
        title: 'Poll seconds',
        description: 'How often runs that are not final are read again.',
        minimum: 1,
        maximum: 60,
        default: 2,
        'x-kn-order': 3,
      },
      flowRunRoute: {
        type: 'string',
        title: 'Flow run route',
        description: "Opens a flow.run job run's flow run, with the param id.",
        'x-kn-ref': routeRef,
        'x-kn-order': 4,
      },
    },
    required: ['scheduledJob'],
    additionalProperties: false,
  },
  testIds: {
    root: 'job-runs',
    parts: [
      part('job-runs-run-now', 'Posts one job run.'),
      part('job-runs-error', 'Why Run now was refused.'),
      part('job-run', 'One run, with data-status.'),
    ],
  },
  a11y: {
    pattern: 'table',
    keyboard: [{ keys: 'Tab', action: 'Moves to Run now and the flow run links.' }],
    notes: 'A refused run now is announced with its detail.',
  },
};
