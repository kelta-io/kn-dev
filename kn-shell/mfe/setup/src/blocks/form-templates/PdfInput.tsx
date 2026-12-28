// The PDF picker of the New page and of a new edition (kn-dev spec p6/17 R36, R39). The file goes
// to core as base64; nothing here opens it.
import { useT } from '@kn/ui';
import { type ReactNode, useId } from 'react';

export function PdfInput({
  label,
  disabled = false,
  error,
  once = false,
  onFile,
  testId,
}: {
  readonly label: string;
  readonly disabled?: boolean;
  readonly error?: string | undefined;
  /** The file is used at once, so the input empties and takes the same file again. */
  readonly once?: boolean;
  readonly onFile: (file: File) => void;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const id = useId();
  return (
    <div className="flex flex-col gap-1 text-sm">
      <label htmlFor={id} className="font-medium text-muted-fg text-xs">
        {label}
      </label>
      <input
        id={id}
        type="file"
        accept="application/pdf,.pdf"
        disabled={disabled}
        aria-invalid={error !== undefined}
        aria-describedby={`${id}-note`}
        data-testid={testId}
        onChange={(event) => {
          const file = event.target.files?.[0];
          if (once) event.target.value = '';
          if (file !== undefined) onFile(file);
        }}
      />
      <p
        id={`${id}-note`}
        role={error === undefined ? undefined : 'alert'}
        className={error === undefined ? 'text-muted-fg text-xs' : 'text-danger text-xs'}
      >
        {error ?? t('setup.forms.pdfHint')}
      </p>
    </div>
  );
}
