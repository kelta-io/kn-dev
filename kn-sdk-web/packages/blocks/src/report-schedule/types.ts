// The contracts' types under the names the schedule screens use (kn-dev spec p11/06).
import type {
  ReportDeliveryListDelivery,
  ReportOptions,
  ReportResult,
  ReportScheduleRegistrationListRegistration,
  ReportScheduleRequestCondition,
  ReportScheduleRequestNamed,
  ReportScheduleRequestRecipient,
  ReportScheduleRequestSchedule,
  ReportScheduleRunRequestRun,
  ReportSubscriptionList,
} from '@kn/protocol';

export type Schedule = ReportScheduleRequestSchedule;
export type Attributes = Schedule['attributes'];
export type Condition = ReportScheduleRequestCondition;
export type Recipient = ReportScheduleRequestRecipient;
export type Named = ReportScheduleRequestNamed;
export type Channel = Attributes['channels'][number];
export type Attached = Attributes['attach'][number];
export type Format = Attached['format'];
export type Run = ReportScheduleRunRequestRun;
export type Delivery = ReportDeliveryListDelivery;
export type Subscription = ReportSubscriptionList['data'][number];
export type Registration = ReportScheduleRegistrationListRegistration;
export type Options = ReportOptions['data']['attributes'];

/** One of a report's questions, as `report-page.v1` serves it. */
export interface PageParameter {
  readonly key: string;
  readonly type: 'dateRange' | 'date' | 'number' | 'text' | 'boolean' | 'choice' | 'reference';
  readonly label: string;
  readonly required: boolean;
  readonly multiple: boolean;
  readonly options?: readonly { readonly value: string; readonly label: string }[];
  readonly default: unknown;
}

export interface PageDataset {
  readonly key: string;
  readonly title: string;
  readonly kind: 'groups' | 'records' | 'blend';
  readonly status: 'ok' | 'refused' | 'noAccess';
}

/** A node of the page's `view.v1` layout. */
export interface PageNode {
  readonly type?: string;
  readonly slots?: Readonly<Record<string, readonly PageNode[]>>;
}

/** What `GET /api/reports/{id}` serves as `page`, as far as these screens read it. */
export interface Page {
  readonly title: string;
  readonly parameters: readonly PageParameter[];
  readonly datasets: readonly PageDataset[];
  readonly layout: { readonly nodes: readonly PageNode[] };
  readonly actions: readonly string[];
  readonly summary?: boolean;
}

export type Result = ReportResult;

export interface ReportInfo {
  readonly id: string;
  readonly title: string;
  readonly page: Page;
  /** They keep it: they may share it with people who cannot open it (R3). */
  readonly keeps: boolean;
}
