// Labelled controls of the document template editor: a label tied to its control by id, so a
// screen reader names every select, input and checkbox, and a click on the label reaches it.
import { Checkbox, type CheckboxProps, Label } from '@kn/ui';
import { cloneElement, type ReactElement, type ReactNode, useId } from 'react';

/** A label above one control; the control gets the label's id. */
export function Labeled({
  label,
  children,
}: {
  readonly label: string;
  readonly children: ReactElement<{ id?: string }>;
}): ReactNode {
  const id = useId();
  return (
    <div className="flex flex-col gap-1 text-sm">
      <Label htmlFor={id}>{label}</Label>
      {cloneElement(children, { id })}
    </div>
  );
}

/** A checkbox with its label beside it. */
export function CheckField({ label, ...rest }: CheckboxProps & { readonly label: string }): ReactNode {
  const id = useId();
  return (
    <div className="flex items-center gap-2 text-sm">
      <Checkbox id={id} {...rest} />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
}
