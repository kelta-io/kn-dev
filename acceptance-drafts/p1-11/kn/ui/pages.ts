/**
 * Page objects for the `kn/ui/` suite (spec 11 §Page components). Ports of kn-acceptance
 * `ui/pages/*` with the same test ids, except where README.md lists a difference. Not a test
 * file. Status: not yet run.
 */
import type { Locator, Page } from '@playwright/test';
import { dialog, tenantPath, waitForContentReady } from '../../support';

const ROW = '[data-testid^="collection-row-"]';

export class CollectionsListPage {
  readonly container: Locator;
  readonly table: Locator;
  readonly emptyState: Locator;
  readonly createButton: Locator;
  readonly nameFilter: Locator;
  readonly statusFilter: Locator;
  readonly showSystemToggle: Locator;
  readonly pagination: Locator;
  readonly rows: Locator;

  constructor(private readonly page: Page) {
    this.container = page.getByTestId('collections-page');
    this.table = page.getByTestId('collections-table');
    this.emptyState = page.getByTestId('empty-state');
    this.createButton = page.getByTestId('create-collection-button');
    this.nameFilter = page.getByTestId('name-filter');
    this.statusFilter = page.getByTestId('status-filter');
    this.showSystemToggle = page.getByTestId('show-system-toggle');
    this.pagination = page.getByTestId('pagination');
    this.rows = page.locator(ROW);
  }

  async goto(): Promise<void> {
    await this.page.goto(tenantPath('/collections'));
    await waitForContentReady(this.page, this.table.or(this.emptyState));
  }

  async waitForRows(): Promise<void> {
    await waitForContentReady(this.page, this.rows.first());
  }

  /** Cell 0 of every row: the API name (spec R17). */
  async names(): Promise<string[]> {
    return (await this.rows.locator('td:nth-child(1)').allTextContents()).map((text) => text.trim());
  }

  async sortBy(column: 'name' | 'created' | 'updated'): Promise<void> {
    await this.page.getByTestId(`header-${column}`).click();
  }

  row(index: number): Locator {
    return this.page.getByTestId(`collection-row-${index}`);
  }

  async delete(index: number): Promise<void> {
    await this.page.getByTestId(`delete-button-${index}`).click();
    await this.page.getByTestId('confirm-dialog-confirm').click();
  }
}

export class CollectionWizardPage {
  readonly container: Locator;
  readonly displayNameInput: Locator;
  readonly nameInput: Locator;
  readonly descriptionInput: Locator;
  readonly activeCheckbox: Locator;
  readonly addFieldButton: Locator;
  readonly noFields: Locator;
  readonly fieldsTable: Locator;
  readonly reviewDisplayName: Locator;
  readonly reviewName: Locator;
  readonly nextButton: Locator;
  readonly backButton: Locator;
  readonly createButton: Locator;

  constructor(private readonly page: Page) {
    this.container = page.getByTestId('collection-wizard-page');
    this.displayNameInput = page.getByTestId('wizard-display-name-input');
    this.nameInput = page.getByTestId('wizard-name-input');
    this.descriptionInput = page.getByTestId('wizard-description-input');
    this.activeCheckbox = page.getByTestId('wizard-active-checkbox');
    this.addFieldButton = page.getByTestId('wizard-add-field-button');
    this.noFields = page.getByTestId('wizard-no-fields');
    this.fieldsTable = page.getByTestId('wizard-fields-table');
    this.reviewDisplayName = page.getByTestId('wizard-review-display-name');
    this.reviewName = page.getByTestId('wizard-review-name');
    this.nextButton = page.getByTestId('wizard-next-button');
    this.backButton = page.getByTestId('wizard-back-button');
    this.createButton = page.getByTestId('wizard-create-button');
  }

  async goto(): Promise<void> {
    await this.page.goto(tenantPath('/collections/new'));
    await waitForContentReady(this.page, this.container);
  }

  async fillBasics(info: { displayName?: string; name?: string; description?: string }): Promise<void> {
    if (info.displayName !== undefined) {
      await this.displayNameInput.fill(info.displayName);
    }
    if (info.name !== undefined) {
      await this.nameInput.fill(info.name);
    }
    if (info.description !== undefined) {
      await this.descriptionInput.fill(info.description);
    }
  }

  /** The step whose circle has `aria-current="step"` (1-based). Reference: a CSS class. */
  async currentStep(): Promise<number> {
    const current = this.page.locator('[data-testid^="wizard-step-circle-"][aria-current="step"]');
    const id = (await current.getAttribute('data-testid')) ?? '';
    return Number(id.replace('wizard-step-circle-', ''));
  }

  /** Opens the field dialog, fills it and adds the field (spec: the field dialog). */
  async addField(field: { name: string; displayName: string; type: string }): Promise<void> {
    await this.addFieldButton.click();
    await fillFieldDialog(this.page, field);
  }
}

/** The field dialog of the wizard and the collection detail; `type` is a field type name. */
export async function fillFieldDialog(page: Page, field: { name: string; displayName: string; type: string }): Promise<void> {
  const form = dialog(page);
  await form.getByLabel('Name', { exact: true }).fill(field.name);
  await form.getByLabel('Display name').fill(field.displayName);
  await form.getByLabel('Type').selectOption(field.type);
  await form.getByRole('button', { name: 'Add field' }).click();
}

export class CollectionDetailPage {
  readonly container: Locator;
  readonly title: Locator;
  readonly fieldsTable: Locator;
  readonly fieldRows: Locator;
  readonly addFieldButton: Locator;
  readonly editButton: Locator;
  readonly deleteButton: Locator;

  constructor(private readonly page: Page) {
    this.container = page.getByTestId('collection-detail-page');
    this.title = page.getByTestId('collection-title');
    this.fieldsTable = page.getByTestId('fields-table');
    this.fieldRows = page.locator('[data-testid^="field-row-"]');
    this.addFieldButton = page.getByTestId('add-field-button');
    this.editButton = page.getByTestId('edit-button');
    this.deleteButton = page.getByTestId('delete-button');
  }

  async goto(id: string): Promise<void> {
    await this.page.goto(tenantPath(`/collections/${id}`));
    await waitForContentReady(this.page, this.title);
  }

  /** Cell 0 of every field row: the field's API name (reference: cell 1, after a drag handle). */
  async fieldNames(): Promise<string[]> {
    await waitForContentReady(this.page, this.fieldRows.first());
    return (await this.fieldRows.locator('td:nth-child(1)').allTextContents()).map((text) => text.trim());
  }
}

/** `/app/o/<collection>` or `/resources/<collection>`: the `kn.record-list` block. */
export class RecordListPage {
  readonly table: Locator;
  readonly emptyState: Locator;
  readonly rows: Locator;
  readonly searchInput: Locator;
  readonly pagination: Locator;
  readonly newButton: Locator;

  constructor(
    private readonly page: Page,
    private readonly base: string,
  ) {
    this.table = page.getByTestId('data-table');
    this.emptyState = page.getByTestId('empty-state');
    this.rows = this.table.locator('tbody tr');
    this.searchInput = page.getByTestId('search-input');
    this.pagination = page.getByTestId('pagination');
    this.newButton = page.getByRole('button', { name: /new|create/i }).or(page.getByRole('link', { name: /new|create/i }));
  }

  static app(page: Page, collection: string): RecordListPage {
    return new RecordListPage(page, `/app/o/${collection}`);
  }

  static resources(page: Page, collection: string): RecordListPage {
    return new RecordListPage(page, `/resources/${collection}`);
  }

  async goto(): Promise<void> {
    await this.page.goto(tenantPath(this.base));
    await waitForContentReady(this.page, this.table.or(this.emptyState));
  }

  /** The text of column `name` in every row, in order. */
  async column(header: string): Promise<string[]> {
    const headers = (await this.table.locator('thead th').allTextContents()).map((text) => text.trim());
    const index = headers.findIndex((text) => text.startsWith(header));
    if (index < 0) {
      throw new Error(`no column ${header} in ${headers.join(', ')}`);
    }
    return (await this.rows.locator(`td:nth-child(${index + 1})`).allTextContents()).map((text) => text.trim());
  }
}

/** `/app/o/<collection>/new` and `/app/o/<collection>/<id>/edit`: the `kn.record-form` block. */
export class RecordFormPage {
  readonly formFields: Locator;
  readonly saveButton: Locator;
  readonly cancelButton: Locator;

  constructor(private readonly page: Page) {
    this.formFields = page.getByTestId('form-fields');
    this.saveButton = page.getByTestId('save-button');
    this.cancelButton = page.getByTestId('cancel-button');
  }

  async gotoNew(collection: string): Promise<void> {
    await this.page.goto(tenantPath(`/app/o/${collection}/new`));
    await waitForContentReady(this.page, this.formFields);
  }

  async gotoEdit(collection: string, id: string): Promise<void> {
    await this.page.goto(tenantPath(`/app/o/${collection}/${id}/edit`));
    await waitForContentReady(this.page, this.formFields);
  }

  async fill(field: string, value: string): Promise<void> {
    await this.page.getByTestId(`field-${field}`).fill(value);
  }
}

/** `/app/o/<collection>/<id>`: the `kn.record-detail` block. */
export class RecordDetailPage {
  readonly fieldValues: Locator;
  readonly editButton: Locator;
  readonly moreActions: Locator;

  constructor(private readonly page: Page) {
    this.fieldValues = page.getByTestId('field-values');
    this.editButton = page.getByTestId('edit-button');
    this.moreActions = page.getByRole('button', { name: /more actions/i });
  }

  async goto(collection: string, id: string): Promise<void> {
    await this.page.goto(tenantPath(`/app/o/${collection}/${id}`));
    await waitForContentReady(this.page, this.fieldValues);
  }

  async delete(): Promise<void> {
    await this.moreActions.click();
    await this.page.getByTestId('delete-button').click();
  }
}

/** `/setup`: test ids keyed by route name (spec C7), the reference by sanitized path. */
export class SetupHubPage {
  readonly container: Locator;
  readonly searchInput: Locator;
  readonly searchClear: Locator;
  readonly stats: Locator;
  readonly categories: Locator;

  constructor(private readonly page: Page) {
    this.container = page.getByTestId('setup-home-page');
    this.searchInput = page.getByTestId('setup-search-input');
    this.searchClear = page.getByTestId('setup-search-clear');
    this.stats = page.getByTestId('setup-stats');
    this.categories = page.locator('[data-testid^="setup-category-"]');
  }

  async goto(): Promise<void> {
    await this.page.goto(tenantPath('/setup'));
    await waitForContentReady(this.page, this.container);
  }

  item(route: string): Locator {
    return this.page.getByTestId(`setup-item-${route}`);
  }

  pin(route: string): Locator {
    return this.page.getByTestId(`setup-pin-${route}`);
  }

  pinned(route: string): Locator {
    return this.page.getByTestId(`setup-pinned-${route}`);
  }

  recent(route: string): Locator {
    return this.page.getByTestId(`setup-recent-${route}`);
  }

  group(key: string): Locator {
    return this.page.getByTestId(`setup-group-${key}`);
  }

  filterTab(key: string): Locator {
    return this.page.getByTestId(`setup-filter-${key}`);
  }

  async clearLocalShortcuts(): Promise<void> {
    await this.page.evaluate(() => {
      localStorage.removeItem('kelta:setup:pinned');
      localStorage.removeItem('kelta:setup:recent');
    });
  }
}

export class ResourceBrowserPage {
  readonly container: Locator;
  readonly grid: Locator;
  readonly cards: Locator;
  readonly search: Locator;
  readonly clearSearch: Locator;
  readonly resultsCount: Locator;
  readonly emptyState: Locator;

  constructor(private readonly page: Page) {
    this.container = page.getByTestId('resource-browser-page');
    this.grid = page.getByTestId('collections-grid');
    this.cards = page.locator('[data-testid^="collection-card-"]');
    this.search = page.getByTestId('collection-search');
    this.clearSearch = page.getByTestId('clear-search');
    this.resultsCount = page.getByTestId('results-count');
    this.emptyState = page.getByTestId('empty-state');
  }

  async goto(): Promise<void> {
    await this.page.goto(tenantPath('/resources'));
    await waitForContentReady(this.page, this.grid.or(this.emptyState));
  }
}
