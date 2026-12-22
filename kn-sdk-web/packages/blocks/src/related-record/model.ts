/**
 * The card model of kn-dev spec p8/29 (`render-models/kn.related-record.v1`, its `$defs/peek`): the
 * core builds it (title, value, rows, link, `status`) and reads the target; a renderer draws it and
 * sends `peek` and `peekClose` for a target the page does not hold yet.
 */
import type { RenderModelRelatedRecord, RenderModelRelatedRecordPeek } from '@kn/protocol';

export type PeekModel = RenderModelRelatedRecordPeek;
export type PeekStatus = PeekModel['status'];
export type PeekRow = NonNullable<PeekModel['rows']>[number];
export type RelatedRecordModel = RenderModelRelatedRecord;
