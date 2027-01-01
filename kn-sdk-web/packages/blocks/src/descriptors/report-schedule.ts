import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.report-schedule`: when a report is sent, to whom and how (kn-dev spec p11/06 R27, R28). */
export const reportScheduleDescriptor: ComponentDescriptor = {
  key: 'kn.report-schedule',
  displayName: 'Report schedule',
  description:
    'Makes a schedule that sends a saved report, or changes one: when, only on a condition, who gets it and how it arrives, beside a picture of what they get. It can send a test to the person who makes it.',
  category: 'data',
  icon: 'calendar-clock',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'ReportSchedule' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      report: {
        type: 'string',
        title: 'Report',
        description: 'The id of the report a new schedule sends.',
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      schedule: {
        type: 'string',
        title: 'Schedule',
        description: 'The id of the schedule to change, in place of a report.',
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-report-schedule',
    parts: [
      { id: 'kn-report-schedule-add', description: 'Finds a person, profile or part of the organization to add.' },
      { id: 'kn-report-schedule-confirm', description: "Confirms sending one person's figures to others." },
      { id: 'kn-report-schedule-failure', description: 'What went wrong.' },
      { id: 'kn-report-schedule-next', description: 'The next three times.' },
      { id: 'kn-report-schedule-picture', description: 'What arrives, with the figures of now.' },
      { id: 'kn-report-schedule-recipient', description: 'One recipient.' },
      { id: 'kn-report-schedule-start', description: 'Starts the schedule, or saves its changes.' },
      { id: 'kn-report-schedule-test', description: 'Sends a test to the person who makes it.' },
      { id: 'kn-report-schedule-{part}', description: 'A smaller part: a control of one setting.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the settings in the order they are read, then the two buttons.' },
      { keys: 'Arrow keys', action: 'Choose among the options of one setting.' },
      { keys: 'Enter', action: 'On a person who was found: adds them.' },
    ],
    notes: 'The picture is not in the tab order: the report itself is one link away. Every refusal is said aloud.',
  },
};

/** `kn.report-schedule-runs`: what a schedule sent, and its pause (kn-dev spec p11/06 R13, R29). */
export const reportScheduleRunsDescriptor: ComponentDescriptor = {
  key: 'kn.report-schedule-runs',
  displayName: 'Report schedule runs',
  description:
    'One schedule and its history: each run, and what happened for each person. It pauses, resumes, sends now, opens the settings and deletes.',
  category: 'data',
  icon: 'history',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'ReportScheduleRuns' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    required: ['schedule'],
    properties: {
      schedule: {
        type: 'string',
        title: 'Schedule',
        description: 'The id of the schedule.',
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-report-schedule-runs',
    parts: [
      { id: 'kn-report-schedule-delivery', description: 'What happened for one person.' },
      { id: 'kn-report-schedule-pause', description: 'Pauses the schedule.' },
      { id: 'kn-report-schedule-resume', description: 'Starts a paused schedule again.' },
      { id: 'kn-report-schedule-run', description: 'One run; it opens to its deliveries.' },
      { id: 'kn-report-schedule-send-now', description: 'Sends it now.' },
      { id: 'kn-report-schedule-{part}', description: 'A smaller part: a button, a state or a dialog.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the buttons and the runs.' },
      { keys: 'Enter', action: 'On a run: shows or hides what happened for each person.' },
    ],
  },
};

/** `kn.report-schedule-list`: what a person sends and gets, or every schedule (kn-dev spec p11/06 R24, R30). */
export const reportScheduleListDescriptor: ComponentDescriptor = {
  key: 'kn.report-schedule-list',
  displayName: 'Report schedules',
  description:
    'The reports a person sends and the ones they get, each of which they can stop. For the workspace: every schedule, without its report, for an administrator to stop.',
  category: 'data',
  icon: 'calendar-clock',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'ReportScheduleList' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      scope: {
        enum: ['mine', 'workspace'],
        default: 'mine',
        title: 'Schedules',
        description: 'The reader’s own, or every one of the workspace (Manage Reports only).',
        'x-kn-order': 0,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-report-schedules',
    parts: [
      { id: 'kn-report-schedules-registration', description: 'One schedule in the list of the workspace.' },
      { id: 'kn-report-schedules-row', description: 'One schedule the reader sends.' },
      { id: 'kn-report-schedules-stop', description: 'Stops getting a report, or starts again.' },
      { id: 'kn-report-schedules-stop-all', description: 'Stops a schedule for everyone.' },
      { id: 'kn-report-schedules-subscription', description: 'One report the reader gets.' },
      { id: 'kn-report-schedules-{part}', description: 'A smaller part: a group, a button or a dialog.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [{ keys: 'Tab', action: 'Moves through the schedules and their buttons.' }],
  },
};
