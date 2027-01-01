// A report begun from a list (kn-dev spec p11/07 R12, R13): what the list had and the report does not is
// said before the builder opens. The builder reads the report from the tab, once.
import { HANDED_QUERY, handReport, useBlocks } from '@kn/blocks';
import { Button, Dialog, toast, useT } from '@kn/ui';
import { type ReactNode, useEffect } from 'react';

/** The core's `report.build` effect. */
export interface BegunReport {
  readonly definition: unknown;
  readonly leftOut: readonly string[];
}

export function ReportFromList({
  begun,
  onDone,
}: {
  readonly begun: BegunReport;
  readonly onDone: () => void;
}): ReactNode {
  const t = useT();
  const { editing, navigation, userId } = useBlocks();
  const go = (): void => {
    onDone();
    if (handReport(editing?.drafts ?? null, userId ?? '', begun.definition)) {
      navigation.navigate('core.app.report-new', {}, { query: HANDED_QUERY });
    } else toast(t('blocks.list.report.failed'), 'danger');
  };
  const whole = begun.leftOut.length === 0;
  // biome-ignore lint/correctness/useExhaustiveDependencies: once for each report
  useEffect(() => {
    if (whole) go();
  }, [begun]);
  if (whole) return null;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onDone();
      }}
      testId="report-left-out"
      title={t('blocks.list.report.leftOutTitle')}
      description={t('blocks.list.report.leftOut')}
      footer={
        <>
          <Button variant="secondary" testId="report-left-out-cancel" onClick={onDone}>
            {t('blocks.list.report.cancel')}
          </Button>
          <Button testId="report-left-out-go" onClick={go}>
            {t('blocks.list.report.go')}
          </Button>
        </>
      }
    >
      <ul className="m-0 list-disc ps-5 text-sm">
        {begun.leftOut.map((line) => (
          <li key={line}>{line}</li>
        ))}
      </ul>
    </Dialog>
  );
}
