// Where in the frame a chrome part is drawn (kn-dev spec p8/36 R1, R4, R5). A part reads it to pick
// its form: a row in the sidebar, an icon in the rail and the top bar.
import { createContext, useContext } from 'react';

export type FramePlace = 'sidebar' | 'rail' | 'panel' | 'bar' | 'header';

export interface FrameValue {
  readonly place: FramePlace;
  /**
   * The top bar already draws the brand, search, the `bar` links and the user menu, so those parts
   * draw nothing in the panel and the header: one search shortcut, one user menu on the page.
   */
  readonly covered: boolean;
  /** The navigation landmark's name. */
  readonly label: string;
  /** Closes the panel: a choice was made. */
  readonly close: () => void;
  /** Asks for the whole width (R13); the answer gives it back. */
  readonly holdFullPage: () => () => void;
}

export const FrameContext = createContext<FrameValue | null>(null);

/** The frame around this part; null outside one (the bare chrome, a test). */
export const useFrame = (): FrameValue | null => useContext(FrameContext);

/** Whether a part is drawn as an icon alone: in the rail, the top bar, or outside a frame. */
export function useIconOnly(): boolean {
  const place = useFrame()?.place;
  return place !== 'sidebar' && place !== 'panel';
}
