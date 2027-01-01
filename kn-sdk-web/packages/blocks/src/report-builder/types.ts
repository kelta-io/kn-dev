// The report builder's names for the contracts' types (kn-dev spec p11/04). Pure, as every `.ts` file
// of this folder: no DOM and no React (R36).
import type {
  ReportCheckRequestColumn,
  ReportCheckRequestDatasetShape,
  ReportCheckRequestFix,
  ReportCheckRequestProblem,
  ReportCheckRequestReadingRow,
  ReportCheckRequestResponse,
  ReportDefinition,
  ReportDefinitionBlend,
  ReportDefinitionCalcValue,
  ReportDefinitionCondition,
  ReportDefinitionFilter,
  ReportDefinitionFilterPart,
  ReportDefinitionFunctionValue,
  ReportDefinitionGroups,
  ReportDefinitionLayoutNode,
  ReportDefinitionMetricValue,
  ReportDefinitionParameter,
  ReportDefinitionRecords,
  ReportDefinitionReportKey,
  ReportDefinitionValue,
  ReportResult,
  ReportSource,
} from '@kn/protocol';

export type Report = ReportDefinition;
export type Dataset = Report['datasets'][number];
export type Groups = ReportDefinitionGroups;
export type Records = ReportDefinitionRecords;
export type Blend = ReportDefinitionBlend;
export type Key = ReportDefinitionReportKey;
export type Value = ReportDefinitionValue;
export type FunctionValue = ReportDefinitionFunctionValue;
export type MetricValue = ReportDefinitionMetricValue;
export type CalcValue = ReportDefinitionCalcValue;
export type Calc = CalcValue['calc'];
export type Filter = ReportDefinitionFilter;
export type FilterPart = ReportDefinitionFilterPart;
export type Condition = ReportDefinitionCondition;
export type Parameter = ReportDefinitionParameter;
export type Block = ReportDefinitionLayoutNode;
export type Column = ReportCheckRequestColumn;
export type Shape = ReportCheckRequestDatasetShape;
export type Problem = ReportCheckRequestProblem;
export type Fix = ReportCheckRequestFix;
export type Reading = ReportCheckRequestReadingRow;
export type Checked = ReportCheckRequestResponse['data']['attributes'];
export type Result = ReportResult;
export type ResultDataset = Result['datasets'][number];
export type Card = ReportSource['data']['attributes'];
export type CardField = Card['fields'][number];
export type CardMetric = Card['metrics'][number];

export const isGroups = (dataset: Dataset): dataset is Groups =>
  (dataset as Groups).kind === undefined || dataset.kind === 'groups';
export const isRecords = (dataset: Dataset): dataset is Records => dataset.kind === 'records';
export const isBlend = (dataset: Dataset): dataset is Blend => dataset.kind === 'blend';
export const isCalc = (value: object): value is CalcValue => 'calc' in value;
export const isMetric = (value: object): value is MetricValue => 'metric' in value;
export const isFunction = (value: object): value is FunctionValue => 'fn' in value;
