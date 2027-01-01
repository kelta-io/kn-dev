import { I18nProvider, uiMessages } from '@kn/ui';
import type { Story, StoryDefault } from '@ladle/react';
import type { ReactNode } from 'react';
import { PRESETS } from './date-range/model.ts';
import { blocksMessages } from './messages.ts';
import { ReportScheduleList } from './report-schedule/Lists.tsx';
import { ReportScheduleRuns } from './report-schedule/Runs.tsx';
import { ReportSchedule } from './report-schedule/ScheduleForm.tsx';
import { ALL_ALLOWED } from './testing/fixtures.ts';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { useOpened } from './testing/opened.ts';
import { ReportCore } from './testing/reportCore.tsx';
import { fakeSchedulePort, ME, optionsOf, REPORT_ID, scheduleOf } from './testing/reportSchedule.ts';

/** Keyboard and ARIA notes: the descriptors' `a11y` (kn-dev spec p11/06 R27–R30). */
export default {
  title: 'blocks/ReportSchedule',
  meta: {
    components: [
      'kn.report-schedule',
      'kn.report-schedule-runs',
      'kn.report-schedule-list',
      'kn.report-page',
      'kn.chart',
      'kn.stat',
    ],
    nodes: ['kn.report-page', 'kn.chart', 'kn.stat'],
  },
} satisfies StoryDefault;

/** The workspace's words for the periods, which its manifest serves. */
const WORDS = {
  ...uiMessages,
  ...blocksMessages,
  ...Object.fromEntries(
    PRESETS.map(({ key }) => [
      `kn.date-range.preset.${key}`,
      (key.charAt(0).toUpperCase() + key.slice(1)).replaceAll('-', ' '),
    ]),
  ),
};
const Core = ({ children }: { readonly children: ReactNode }): ReactNode => (
  <I18nProvider messages={WORDS}>
    <ReportCore>{children}</ReportCore>
  </I18nProvider>
);

const PERMISSIONS = {
  ...ALL_ALLOWED,
  systemPermissions: { ...ALL_ALLOWED.systemPermissions, EXPORT_REPORTS: true, MANAGE_REPORTS: true },
};
const PORT = fakeSchedulePort({
  calendars: async () => [{ key: 'office', name: 'Office days' }],
  options: async () => optionsOf({ domains: ['partner.example'], chat: ['orders-team'] }),
});

/** A stored schedule with more in it: a condition, and somebody who cannot open the report. */
const FULL = scheduleOf({
  condition: { dataset: 'orders', value: 'amount', of: 'total', is: 'risesBy', amount: '0.1', repeat: 'onChange' },
  attach: [{ format: 'pdf' }],
  recipients: [
    { kind: 'user', id: ME, name: 'Ada Park' },
    { kind: 'user', id: 'usr_3', name: 'Cleo Nkemelu' },
    { kind: 'node', id: 'org_1', name: 'North', includeBelow: true },
  ],
} as never);

export const New: Story = () => (
  <FakeBlocks server={sampleServer()} userId={ME} permissions={PERMISSIONS}>
    <Core>
      <div className="p-4">
        <ReportSchedule port={PORT} report={REPORT_ID} />
      </div>
    </Core>
  </FakeBlocks>
);

const FULL_PORT = fakeSchedulePort({}, FULL);
export const Full: Story = () => (
  <FakeBlocks server={sampleServer()} userId={ME} permissions={PERMISSIONS}>
    <Core>
      <div className="p-4">
        <ReportSchedule port={FULL_PORT} schedule="rsc_1" />
      </div>
    </Core>
  </FakeBlocks>
);

const COPY_PORT = fakeSchedulePort({}, scheduleOf({ data: 'copy', active: false, pausedReason: 'copyChanged' }));
/** What they agree to before a copy of their figures goes out (R22, R23). */
export const ConfirmCopy: Story = () => {
  useOpened('kn-report-schedule-start');
  return (
    <FakeBlocks server={sampleServer()} userId={ME} permissions={PERMISSIONS}>
      <Core>
        <div className="p-4">
          <ReportSchedule port={COPY_PORT} schedule="rsc_1" />
        </div>
      </Core>
    </FakeBlocks>
  );
};

const RUNS_PORT = fakeSchedulePort();
export const Runs: Story = () => (
  <FakeBlocks server={sampleServer()} userId={ME} permissions={PERMISSIONS}>
    <div className="p-4">
      <ReportScheduleRuns port={RUNS_PORT} schedule="rsc_1" />
    </div>
  </FakeBlocks>
);

const LIST_PORT = fakeSchedulePort();
export const Scheduled: Story = () => (
  <FakeBlocks server={sampleServer()} userId={ME} permissions={PERMISSIONS}>
    <div className="p-4">
      <ReportScheduleList port={LIST_PORT} />
    </div>
  </FakeBlocks>
);

export const Workspace: Story = () => (
  <FakeBlocks server={sampleServer()} userId={ME} permissions={PERMISSIONS}>
    <div className="p-4">
      <ReportScheduleList port={LIST_PORT} scope="workspace" />
    </div>
  </FakeBlocks>
);
