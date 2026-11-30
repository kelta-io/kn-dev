/**
 * The descriptors of every exported component of `@kn/blocks` (spec p2/09 → kn-sdk-web), the
 * subpath export `@kn/blocks/descriptors`. Runtime code never imports this directory (K7).
 */
import type { ComponentDescriptor } from '@kn/sdk';
import { accordionDescriptor } from './accordion.ts';
import { accordionItemDescriptor } from './accordion-item.ts';
import { actionButtonDescriptor } from './action-button.ts';
import { alertDescriptor } from './alert.ts';
import { blocksProviderDescriptor } from './blocks-provider.ts';
import { cardDescriptor } from './card.ts';
import { chartDescriptor } from './chart.ts';
import { choiceInputDescriptor } from './choice-input.ts';
import { columnChooserDescriptor } from './column-chooser.ts';
import { confirmDialogDescriptor } from './confirm-dialog.ts';
import { dataTableDescriptor } from './data-table.ts';
import { dateRangeInputDescriptor } from './date-range-input.ts';
import { favoriteToggleDescriptor } from './favorite-toggle.ts';
import { fieldControlDescriptor } from './field-control.ts';
import { fieldValueDescriptor } from './field-value.ts';
import { filterBuilderDescriptor } from './filter-builder.ts';
import { formulaEditorDescriptor } from './formula-editor.ts';
import { htmlDocumentDescriptor } from './html-document.ts';
import { intervalTreeDescriptor } from './interval-tree.ts';
import { jsonSchemaFormDescriptor } from './json-schema-form.ts';
import { listModePickerDescriptor } from './list-mode-picker.ts';
import { menuTreeDescriptor } from './menu-tree.ts';
import { moduleRouteButtonDescriptor } from './module-route-button.ts';
import { progressDescriptor } from './progress.ts';
import { propertyListDescriptor } from './property-list.ts';
import { recordConflictDialogDescriptor } from './record-conflict-dialog.ts';
import { recordControlDescriptor } from './record-control.ts';
import { recordDetailDescriptor } from './record-detail.ts';
import { recordFieldDescriptor } from './record-field.ts';
import { recordFormDescriptor } from './record-form.ts';
import { recordHeaderDescriptor } from './record-header.ts';
import { recordInputDescriptor } from './record-input.ts';
import { recordListDescriptor } from './record-list.ts';
import { recordPageProviderDescriptor } from './record-page-provider.ts';
import { recordSectionDescriptor } from './record-section.ts';
import { relatedListDescriptor } from './related-list.ts';
import { routeLinkDescriptor } from './route-link.ts';
import { searchBoxDescriptor } from './search-box.ts';
import { stagePathDescriptor } from './stage-path.ts';
import { statDescriptor } from './stat.ts';
import { tabDescriptor } from './tab.ts';
import { tabsDescriptor } from './tabs.ts';
import { textInputDescriptor } from './text-input.ts';
import { themeTokensDescriptor } from './theme-tokens.ts';
import { timelineDescriptor } from './timeline.ts';
import { treeDescriptor } from './tree.ts';
import { treeSelectDescriptor } from './tree-select.ts';
import { uploadButtonDescriptor } from './upload-button.ts';

export {
  accordionDescriptor,
  accordionItemDescriptor,
  actionButtonDescriptor,
  alertDescriptor,
  blocksProviderDescriptor,
  cardDescriptor,
  chartDescriptor,
  choiceInputDescriptor,
  columnChooserDescriptor,
  confirmDialogDescriptor,
  dataTableDescriptor,
  dateRangeInputDescriptor,
  favoriteToggleDescriptor,
  fieldControlDescriptor,
  fieldValueDescriptor,
  filterBuilderDescriptor,
  formulaEditorDescriptor,
  htmlDocumentDescriptor,
  intervalTreeDescriptor,
  jsonSchemaFormDescriptor,
  listModePickerDescriptor,
  menuTreeDescriptor,
  moduleRouteButtonDescriptor,
  progressDescriptor,
  propertyListDescriptor,
  recordConflictDialogDescriptor,
  recordControlDescriptor,
  recordDetailDescriptor,
  recordFieldDescriptor,
  recordFormDescriptor,
  recordHeaderDescriptor,
  recordInputDescriptor,
  recordListDescriptor,
  recordPageProviderDescriptor,
  recordSectionDescriptor,
  relatedListDescriptor,
  routeLinkDescriptor,
  searchBoxDescriptor,
  stagePathDescriptor,
  statDescriptor,
  tabDescriptor,
  tabsDescriptor,
  textInputDescriptor,
  themeTokensDescriptor,
  timelineDescriptor,
  treeDescriptor,
  treeSelectDescriptor,
  uploadButtonDescriptor,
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
  recordSectionDescriptor,
  relatedListDescriptor,
  routeLinkDescriptor,
  searchBoxDescriptor,
  themeTokensDescriptor,
  textInputDescriptor,
  choiceInputDescriptor,
  recordInputDescriptor,
  treeDescriptor,
  treeSelectDescriptor,
  dataTableDescriptor,
  intervalTreeDescriptor,
  uploadButtonDescriptor,
  htmlDocumentDescriptor,
  propertyListDescriptor,
  chartDescriptor,
  statDescriptor,
  dateRangeInputDescriptor,
  tabsDescriptor,
  tabDescriptor,
  accordionDescriptor,
  accordionItemDescriptor,
  cardDescriptor,
  alertDescriptor,
  stagePathDescriptor,
  timelineDescriptor,
  progressDescriptor,
];
