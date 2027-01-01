/**
 * The descriptors of every exported component of `@kn/blocks` (spec p2/09 → kn-sdk-web), the
 * subpath export `@kn/blocks/descriptors`. Runtime code never imports this directory (K7).
 */
import type { ComponentDescriptor } from '@kn/sdk';
import { accordionDescriptor } from './accordion.ts';
import { accordionItemDescriptor } from './accordion-item.ts';
import { actionButtonDescriptor } from './action-button.ts';
import { addCountriesButtonDescriptor } from './add-countries-button.ts';
import { alertDescriptor } from './alert.ts';
import { blocksProviderDescriptor } from './blocks-provider.ts';
import { cardDescriptor } from './card.ts';
import { chartDescriptor } from './chart.ts';
import { choiceInputDescriptor } from './choice-input.ts';
import { columnChooserDescriptor } from './column-chooser.ts';
import { confirmDialogDescriptor } from './confirm-dialog.ts';
// Kn-dev spec p2/45: the composites.
import { dashboardDescriptor, dashboardTileDescriptor } from './dashboard.ts';
import { dataTableDescriptor } from './data-table.ts';
import { dateRangeInputDescriptor } from './date-range-input.ts';
import { definedValuesDescriptor } from './defined-values.ts';
import { drawerDescriptor } from './drawer.ts';
import { favoriteToggleDescriptor } from './favorite-toggle.ts';
import { fieldBinderDescriptor } from './field-binder.ts';
import { fieldControlDescriptor } from './field-control.ts';
import { fieldDisplayEditorDescriptor } from './field-display-editor.ts';
import { fieldValueDescriptor } from './field-value.ts';
import { filterBuilderDescriptor } from './filter-builder.ts';
import { formulaEditorDescriptor } from './formula-editor.ts';
import { htmlDocumentDescriptor } from './html-document.ts';
import { iconPickerDescriptor } from './icon-picker.ts';
import { imageDescriptor } from './image.ts';
import { inboxDescriptor } from './inbox.ts';
import { intervalTreeDescriptor } from './interval-tree.ts';
import { jsonSchemaFormDescriptor } from './json-schema-form.ts';
import { listModePickerDescriptor } from './list-mode-picker.ts';
import { mapDescriptor } from './map.ts';
import { mediaReviewDescriptor } from './media-review.ts';
import { menuTreeDescriptor } from './menu-tree.ts';
import { moduleRouteButtonDescriptor } from './module-route-button.ts';
import { orgNodeUsageDescriptor } from './org-node-usage.ts';
import { pivotDescriptor } from './pivot.ts';
import { progressDescriptor } from './progress.ts';
import { propertyListDescriptor } from './property-list.ts';
import { recordComposerDescriptor } from './record-composer.ts';
import { recordConflictDialogDescriptor } from './record-conflict-dialog.ts';
import { recordControlDescriptor } from './record-control.ts';
import { recordDetailDescriptor } from './record-detail.ts';
import { recordFieldDescriptor } from './record-field.ts';
import { recordFormDescriptor } from './record-form.ts';
import { recordHeaderDescriptor } from './record-header.ts';
import { recordInputDescriptor } from './record-input.ts';
import { favoritesDescriptor, recentItemsDescriptor } from './record-links.ts';
import { recordListDescriptor } from './record-list.ts';
import { recordPageProviderDescriptor } from './record-page-provider.ts';
import { recordPagerDescriptor } from './record-pager.ts';
import { recordSectionDescriptor } from './record-section.ts';
import { relatedListDescriptor } from './related-list.ts';
import { relatedRecordDescriptor } from './related-record.ts';
import { reportAskDescriptor } from './report-ask.ts';
import { reportBuilderDescriptor } from './report-builder.ts';
import { reportPageDescriptor } from './report-page.ts';
import { homeReportsDescriptor, recordReportsDescriptor, reportDescriptor } from './report-places.ts';
import {
  reportScheduleDescriptor,
  reportScheduleListDescriptor,
  reportScheduleRunsDescriptor,
} from './report-schedule.ts';
import { routeLinkDescriptor } from './route-link.ts';
import { scanInputDescriptor } from './scan-input.ts';
import { searchBoxDescriptor } from './search-box.ts';
import { signatureInputDescriptor } from './signature-input.ts';
import { sliderInputDescriptor } from './slider-input.ts';
import { splitViewDescriptor } from './split-view.ts';
import { stagePathDescriptor } from './stage-path.ts';
import { statDescriptor } from './stat.ts';
import { tabDescriptor } from './tab.ts';
import { tabsDescriptor } from './tabs.ts';
import { tagInputDescriptor } from './tag-input.ts';
import { textDescriptor } from './text.ts';
import { textInputDescriptor } from './text-input.ts';
import { themeTokensDescriptor } from './theme-tokens.ts';
import { timelineDescriptor } from './timeline.ts';
import { toggleInputDescriptor } from './toggle-input.ts';
import { treeDescriptor } from './tree.ts';
import { treeSelectDescriptor } from './tree-select.ts';
import { uploadButtonDescriptor } from './upload-button.ts';
import { wizardDescriptor, wizardStepDescriptor } from './wizard.ts';

export {
  accordionDescriptor,
  accordionItemDescriptor,
  actionButtonDescriptor,
  addCountriesButtonDescriptor,
  alertDescriptor,
  blocksProviderDescriptor,
  cardDescriptor,
  chartDescriptor,
  choiceInputDescriptor,
  columnChooserDescriptor,
  confirmDialogDescriptor,
  dashboardDescriptor,
  dashboardTileDescriptor,
  dataTableDescriptor,
  dateRangeInputDescriptor,
  definedValuesDescriptor,
  drawerDescriptor,
  favoritesDescriptor,
  favoriteToggleDescriptor,
  fieldControlDescriptor,
  fieldDisplayEditorDescriptor,
  fieldValueDescriptor,
  filterBuilderDescriptor,
  formulaEditorDescriptor,
  homeReportsDescriptor,
  htmlDocumentDescriptor,
  iconPickerDescriptor,
  imageDescriptor,
  inboxDescriptor,
  intervalTreeDescriptor,
  jsonSchemaFormDescriptor,
  listModePickerDescriptor,
  mapDescriptor,
  mediaReviewDescriptor,
  menuTreeDescriptor,
  moduleRouteButtonDescriptor,
  orgNodeUsageDescriptor,
  pivotDescriptor,
  progressDescriptor,
  propertyListDescriptor,
  recentItemsDescriptor,
  recordComposerDescriptor,
  recordConflictDialogDescriptor,
  recordControlDescriptor,
  recordDetailDescriptor,
  recordFieldDescriptor,
  recordFormDescriptor,
  recordHeaderDescriptor,
  recordInputDescriptor,
  recordListDescriptor,
  recordPageProviderDescriptor,
  recordPagerDescriptor,
  recordReportsDescriptor,
  recordSectionDescriptor,
  relatedListDescriptor,
  relatedRecordDescriptor,
  reportAskDescriptor,
  reportBuilderDescriptor,
  reportDescriptor,
  reportPageDescriptor,
  reportScheduleDescriptor,
  reportScheduleListDescriptor,
  reportScheduleRunsDescriptor,
  routeLinkDescriptor,
  scanInputDescriptor,
  searchBoxDescriptor,
  signatureInputDescriptor,
  sliderInputDescriptor,
  splitViewDescriptor,
  stagePathDescriptor,
  statDescriptor,
  tabDescriptor,
  tabsDescriptor,
  tagInputDescriptor,
  textDescriptor,
  textInputDescriptor,
  themeTokensDescriptor,
  timelineDescriptor,
  toggleInputDescriptor,
  treeDescriptor,
  treeSelectDescriptor,
  uploadButtonDescriptor,
  wizardDescriptor,
  wizardStepDescriptor,
};

/** Every descriptor of the package. */
export const DESCRIPTORS: readonly ComponentDescriptor[] = [
  listModePickerDescriptor,
  filterBuilderDescriptor,
  columnChooserDescriptor,
  actionButtonDescriptor,
  blocksProviderDescriptor,
  confirmDialogDescriptor,
  favoriteToggleDescriptor,
  fieldControlDescriptor,
  fieldValueDescriptor,
  formulaEditorDescriptor,
  jsonSchemaFormDescriptor,
  menuTreeDescriptor,
  moduleRouteButtonDescriptor,
  recordConflictDialogDescriptor,
  recordControlDescriptor,
  recordDetailDescriptor,
  recordFieldDescriptor,
  recordFormDescriptor,
  recordHeaderDescriptor,
  recordListDescriptor,
  recordPageProviderDescriptor,
  recordReportsDescriptor,
  recordSectionDescriptor,
  relatedListDescriptor,
  routeLinkDescriptor,
  searchBoxDescriptor,
  themeTokensDescriptor,
  textDescriptor,
  textInputDescriptor,
  choiceInputDescriptor,
  recordInputDescriptor,
  treeDescriptor,
  treeSelectDescriptor,
  iconPickerDescriptor,
  fieldDisplayEditorDescriptor,
  addCountriesButtonDescriptor,
  dataTableDescriptor,
  intervalTreeDescriptor,
  uploadButtonDescriptor,
  homeReportsDescriptor,
  htmlDocumentDescriptor,
  propertyListDescriptor,
  chartDescriptor,
  statDescriptor,
  dateRangeInputDescriptor,
  // Kn-dev spec p2/45 §B, §F: the value inputs.
  toggleInputDescriptor,
  sliderInputDescriptor,
  tagInputDescriptor,
  scanInputDescriptor,
  signatureInputDescriptor,
  definedValuesDescriptor,
  // kn-dev spec p2/45 D, E.
  imageDescriptor,
  mapDescriptor,
  // Kn-dev spec p2/45: the composites.
  wizardDescriptor,
  wizardStepDescriptor,
  splitViewDescriptor,
  recordPagerDescriptor,
  dashboardDescriptor,
  dashboardTileDescriptor,
  tabsDescriptor,
  tabDescriptor,
  accordionDescriptor,
  accordionItemDescriptor,
  cardDescriptor,
  alertDescriptor,
  stagePathDescriptor,
  timelineDescriptor,
  recordComposerDescriptor,
  inboxDescriptor,
  recentItemsDescriptor,
  favoritesDescriptor,
  progressDescriptor,
  // Kn-dev spec p9/13 R10.
  mediaReviewDescriptor,
  orgNodeUsageDescriptor,
  pivotDescriptor,
  reportDescriptor,
  reportAskDescriptor,
  reportBuilderDescriptor,
  reportPageDescriptor,
  reportScheduleDescriptor,
  reportScheduleListDescriptor,
  reportScheduleRunsDescriptor,
  // Kn-dev spec p8/28.
  drawerDescriptor,
  // Kn-dev spec p8/29.
  relatedRecordDescriptor,
  // Kn-dev spec p8/40.
  fieldBinderDescriptor,
];
