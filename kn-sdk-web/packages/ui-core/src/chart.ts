/**
 * What `kn-chart` answers (kn-dev spec p11/04 R23, R31): the pixels of a chart at a size, and the
 * charts that fit a data set. The crate writes both; a renderer only draws them.
 */
export interface ChartGeometry {
  readonly plot: { readonly left: number; readonly top: number; readonly width: number; readonly height: number };
  /** `xIndex` is the index in the model's `xValues`; of a scatter, the tick's own. Null is the empty key. */
  readonly xTicks: readonly { readonly x: number; readonly xIndex: number; readonly label: string | null }[];
  readonly yTicks: readonly { readonly y: number; readonly value: number; readonly label: string }[];
  /** The shown series; `index` is the index in the model's `series`. */
  readonly series: readonly {
    readonly index: number;
    readonly id: string;
    /** Line and area: one SVG path `d`. */
    readonly path?: string;
    readonly bars?: readonly {
      readonly x: number;
      readonly y: number;
      readonly width: number;
      readonly height: number;
      readonly xIndex: number;
      readonly value: number;
    }[];
    readonly points?: readonly { readonly x: number; readonly y: number; readonly xIndex: number }[];
  }[];
  /** Where a pointer or the keyboard finds an x value. */
  readonly targets: readonly { readonly xIndex: number; readonly x: number }[];
  /** The y of the value 0. */
  readonly baseline: number;
  /** Sideways bars, a list per x value, in fractions of the domain. */
  readonly rows?: readonly (readonly {
    readonly index: number;
    readonly xIndex: number;
    readonly start: number;
    readonly size: number;
  }[])[];
  /** A share's ring; `index` is the index in the model's `share.parts`. */
  readonly ring?: {
    readonly x: number;
    readonly y: number;
    readonly outer: number;
    readonly inner: number;
    readonly parts: readonly { readonly index: number; readonly path: string }[];
  };
  /** The reference line: its y, and its place in a sideways domain as a fraction. */
  readonly reference?: { readonly y: number; readonly at: number };
}

/** What `chartSuggest` asks of a data set. */
export interface ChartShape {
  /** How many keys stand on rows and on columns. */
  readonly rows: number;
  readonly columns: number;
  /** Whether the first row key, or the first column key, is a date. */
  readonly time: boolean;
  readonly columnTime: boolean;
  readonly values: number;
  /** Whether the values can share one axis. */
  readonly oneAxis: boolean;
  readonly additive: boolean;
  readonly withheld: boolean;
  /** Known once it has run. */
  readonly groups?: number;
  readonly series?: number;
  readonly longLabels: boolean;
  readonly negative: boolean;
}

export type ChartOffer = {
  readonly kind: 'stat' | 'line' | 'column' | 'bar' | 'area' | 'share' | 'scatter' | 'pivot';
  /** Why it cannot draw the data; null when it can. */
  readonly why: 'noKeys' | 'hasKeys' | 'manyKeys' | 'secondKey' | 'notAdditive' | 'negative' | 'oneValue' | null;
};

export interface ChartSuggestion {
  /** Best first. */
  readonly offers: readonly ChartOffer[];
  readonly reason: 'figures' | 'time' | 'few' | 'long' | 'many' | 'table';
}
