/**
 * The `Files` port (kn-dev spec ops/ui-portability R33, R34): how a block gets a file from the user
 * and hands one back, on any host. The web host's implementation (`web/files.ts`) is the only code
 * with `<input type="file">`, `createObjectURL` and `<a download>`; a native host uses its pickers,
 * camera and share sheet. A block decides a size limit from `size` before it reads a byte, and
 * shows capture or share only when the host offers it.
 */

/** A file the user picked: its bytes are read only when asked. */
export interface PickedFile {
  readonly name: string;
  /** The media type the host knows; `''` when none. */
  readonly type: string;
  /** In bytes. */
  readonly size: number;
  bytes(): Promise<Uint8Array>;
}

export interface FilePick {
  /** Media types or extensions the picker offers; the server checks the type either way. */
  readonly accept?: readonly string[] | undefined;
  /** A hint for the host; the block still checks `size`. */
  readonly maxBytes?: number | null | undefined;
  readonly multiple?: boolean | undefined;
}

export type CaptureKind = 'photo' | 'video' | 'document';

/** A file to hand to the user: its bytes, or a presigned link (spec p6/04) the host opens. */
export interface FileToSave {
  readonly name: string;
  readonly type: string;
  readonly data: Uint8Array | { readonly url: string };
}

export interface Files {
  /** The files the user picked; none when they cancelled. */
  pick(options: FilePick): Promise<readonly PickedFile[]>;
  /** A file the device makes now (camera, scanner); null when cancelled. Absent: no capture. */
  capture?(options: { readonly kind: CaptureKind }): Promise<PickedFile | null>;
  save(file: FileToSave): Promise<void>;
  /** Hands the file to another app. Absent: no share. */
  share?(file: FileToSave): Promise<void>;
}

/** A file over `maxBytes` is refused from its size alone, before any read; null is no limit. */
export function overLimit(file: Pick<PickedFile, 'size'>, maxBytes: number | null): boolean {
  return maxBytes !== null && file.size > maxBytes;
}

/** What a capture makes for a picker of `accept`: a photo for images, a video, else a document. */
export function captureKind(accept: readonly string[]): CaptureKind {
  if (accept.length > 0 && accept.every((type) => type.startsWith('image/'))) return 'photo';
  if (accept.length > 0 && accept.every((type) => type.startsWith('video/'))) return 'video';
  return 'document';
}

/** A host with no files: a pick answers none and a save fails. For hosts and tests without one. */
export const NO_FILES: Files = {
  pick: () => Promise.resolve([]),
  save: () => Promise.reject(new Error('this host saves no files')),
};
