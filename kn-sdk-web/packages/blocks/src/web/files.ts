// The web host's `Files` (kn-dev spec ops/ui-portability R33, R34): the only code with
// `<input type="file">`, `createObjectURL` and `<a download>`. A pick opens the browser's file
// chooser from a detached input (the click that asked is the user's gesture); bytes are read only
// when a block asks. A presigned link is opened as a page load, so the browser saves what the
// store answers. No capture and no share: a browser offers neither to a block.
import type { Files, FileToSave, PickedFile } from '../files.ts';

function picked(file: File): PickedFile {
  return {
    name: file.name,
    type: file.type,
    size: file.size,
    bytes: async () => new Uint8Array(await file.arrayBuffer()),
  };
}

function download(file: FileToSave & { readonly data: Uint8Array }): void {
  const url = URL.createObjectURL(new Blob([file.data as BlobPart], { type: file.type }));
  const link = document.createElement('a');
  link.href = url;
  link.download = file.name;
  link.rel = 'noopener';
  document.body.append(link);
  try {
    link.click();
  } finally {
    link.remove();
    URL.revokeObjectURL(url);
  }
}

export const webFiles: Files = {
  pick: ({ accept, multiple }) =>
    new Promise((resolve) => {
      const input = document.createElement('input');
      input.type = 'file';
      if (accept !== undefined && accept.length > 0) {
        input.accept = accept.join(',');
      }
      input.multiple = multiple === true;
      input.addEventListener('change', () => resolve(Array.from(input.files ?? []).map(picked)), { once: true });
      input.addEventListener('cancel', () => resolve([]), { once: true });
      input.click();
    }),
  save: async (file) => {
    const { data } = file;
    if (data instanceof Uint8Array) {
      download({ ...file, data });
      return;
    }
    window.location.assign(data.url);
  },
};
