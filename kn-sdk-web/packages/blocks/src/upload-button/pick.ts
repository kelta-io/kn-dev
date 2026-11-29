// The upload block's pick port on its own: the shell provides it at boot, and a module of its own
// keeps the block's code out of the shell's entry graph (kn-shell B5).
import { createContext } from 'react';

/**
 * Where the block's own file chooser hands the files the user chose, so the host's `pickFiles`
 * answers the core's `files.pick` with them. Absent, a click only sends `pick` and the host opens
 * its own chooser.
 */
export const UploadPickContext = createContext<((files: readonly File[]) => void) | null>(null);
