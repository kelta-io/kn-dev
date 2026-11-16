// A test run of the saved version (kn-dev spec p3/13 C15, D7): an input form from the flow's input
// schema, or JSON when there is none or by choice; `test: true`; then the run screen.
import { type FormSchema, JsonSchemaForm } from '@kn/blocks';
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { FLOW_RUNS, FLOWS } from '../../api.ts';
import { isObject, type JsonObject } from './document.ts';
import { JsonField } from './JsonField.tsx';
import { detailOf, type Row } from './model.ts';

export interface TestDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly flowId: string;
  readonly inputSchema: unknown;
  readonly onStarted: (runId: string) => void;
}

export function TestDialog({ open, onOpenChange, flowId, inputSchema, onStarted }: TestDialogProps): ReactNode {
  const t = useT();
  const api = useApi();
  const formable = isObject(inputSchema) && isObject(inputSchema.properties);
  const [asJson, setAsJson] = useState(false);
  const [input, setInput] = useState<JsonObject>({});
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const run = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      const answer = await api.post<{ readonly data: Row }>(`/api/${FLOW_RUNS}`, {
        data: {
          type: FLOW_RUNS,
          attributes: { input, test: true },
          relationships: { flow: { data: { type: FLOWS, id: flowId } } },
        },
      });
      onOpenChange(false);
      onStarted(answer.data.data.id);
    } catch (error) {
      setRefusal(detailOf(error));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('core.flows.testTitle')}
      description={t('core.flows.testHint')}
      testId="flow-test-dialog"
      footer={
        <>
          {formable ? (
            <Button type="button" variant="secondary" onClick={() => setAsJson((value) => !value)}>
              {asJson ? t('core.flows.testAsForm') : t('core.flows.testAsJson')}
            </Button>
          ) : null}
          <Button type="button" disabled={busy} testId="flow-test-run" onClick={() => void run()}>
            {t('core.flows.testRun')}
          </Button>
        </>
      }
    >
      {formable && !asJson ? (
        <JsonSchemaForm
          schema={inputSchema as FormSchema}
          value={input}
          idPrefix="flow-test-input"
          onChange={(next) => setInput(next as JsonObject)}
        />
      ) : (
        <JsonField
          id="flow-test-json"
          label={t('core.flows.testInput')}
          value={input}
          rows={8}
          onChange={(value) => setInput(isObject(value) ? value : {})}
        />
      )}
      {refusal === null ? null : (
        <p role="alert" className="text-danger text-sm">
          {refusal}
        </p>
      )}
    </Dialog>
  );
}
