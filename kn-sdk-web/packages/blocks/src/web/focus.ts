// The web renderer's focus move (kn-dev spec ops/ui-portability R19): which field gets focus is
// decided from data (`firstInvalidField`); this moves it, through an element the renderer holds a
// ref to, never a document-wide lookup.

/** Focuses the element under `root` whose id is `id`, else the first focusable one under it. */
export function focusControl(root: HTMLElement | null | undefined, id: string): void {
  if (root === null || root === undefined) {
    return;
  }
  const byId = Array.from(root.querySelectorAll<HTMLElement>('[id]')).find((element) => element.id === id);
  const target =
    byId ?? root.querySelector<HTMLElement>('input, select, textarea, button, [tabindex]:not([tabindex="-1"])');
  target?.focus();
}
