// The web renderer's focus move (kn-dev spec ops/ui-portability R19): which field gets focus is
// decided from data (`firstInvalidField`, the core's `focus` effect); this moves it.
import { flushSync } from 'react-dom';

/** What a user can reach by itself or by script: a fieldset with `tabindex="-1"` counts. */
const FOCUSABLE = ':is(input, select, textarea, button, a[href], [tabindex], [contenteditable="true"]):not(:disabled)';
const FIRST = ':is(input, select, textarea, button, [tabindex]:not([tabindex="-1"])):not(:disabled)';

/** Focuses `control`, or the first control in it when it is only a wrapper; else the first one under `root`. */
function moveTo(root: HTMLElement, control: HTMLElement | null | undefined): void {
  const target =
    control === null || control === undefined
      ? root.querySelector<HTMLElement>(FIRST)
      : control.matches(FOCUSABLE)
        ? control
        : control.querySelector<HTMLElement>(FIRST);
  target?.focus();
}

/** Focuses the element under `root` whose id is `id`, else the first focusable one under it. */
export function focusControl(root: HTMLElement | null | undefined, id: string): void {
  if (root === null || root === undefined) {
    return;
  }
  moveTo(
    root,
    Array.from(root.querySelectorAll<HTMLElement>('[id]')).find((element) => element.id === id),
  );
}

/**
 * The web host's `focus` effect (kn-dev spec p2/46 R51): focus, and the browser's scroll with it,
 * goes to the field's control in the view's node, else to the node's first control. The effect
 * comes with the patch that enables a refused form's controls again and opens the field's section,
 * and React has not drawn that patch yet: a disabled or hidden control takes no focus. So the move
 * waits for the end of the current task's work and has React draw first.
 */
export function focusNode(node: string, field: string | undefined): void {
  queueMicrotask(() => {
    flushSync(() => undefined);
    const root = document.querySelector<HTMLElement>(`[data-testid="view-node-${CSS.escape(node)}"]`);
    if (root === null) {
      return;
    }
    moveTo(
      root,
      field === undefined
        ? undefined
        : // A record form's control (`CoreFieldControl`'s `controlId`); a plain input may carry the
          // field as its `name`; a draft line's control (kn-dev spec p8/32) is `record-field-<field>:<row key>`.
          (root.querySelector<HTMLElement>(`#${CSS.escape(`record-field-${field}`)}`) ??
            root.querySelector<HTMLElement>(`[name="${CSS.escape(field)}"]`) ??
            root.querySelector<HTMLElement>(`[id^="${CSS.escape(`record-field-${field}:`)}"]`)),
    );
  });
}
