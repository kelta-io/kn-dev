/**
 * Page objects for the `acceptance/ui/` suite (spec 11 §Page components). Ports of kn-acceptance
 * `ui/pages/*` with the same test ids, except where README.md lists a difference. Not a test
 * file. Status: not yet run.
 */
import type { Locator, Page } from '@playwright/test';
import { dialog, tenantPath, waitForContentReady } from './ui';

/**
 * Opens the app bar's Views popover (`nav-views`, spec p2/22 → Navigation) and answers its panel.
 * The panel is a portal outside `#main-navigation`, and its links mount only while it is open.
 */
export async function openAppNav(page: Page): Promise<Locator> {
  await page.getByTestId('nav-views').click();
  const panel = page.getByTestId('nav-views-panel');
  await panel.waitFor();
  return panel;
}

/**
 * `/collections`: the `kn.record-list` block over `collections` (spec Collections list). (review
 * 2026-11-01, finding 15) Route data carries no test ids, so the page has the block's default
 * ids: `record-list`, `data-table`, `row-<i>`, `filter-<field>`, `header-<field>`, `new-button`,
 * `edit-button-<i>`, `delete-button-<i>`, `confirm-dialog-confirm`. README.md lists the
 * reference's ids (`collections-page`, `collection-row-<i>`, `name-filter`, …).
 */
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
    this.container = page.getByTestId('record-list');
    this.table = page.getByTestId('data-table');
    this.emptyState = page.getByTestId('empty-state');
    this.createButton = page.getByTestId('new-button');
    this.nameFilter = page.getByTestId('filter-name');
    this.statusFilter = page.getByTestId('filter-active');
    this.showSystemToggle = page.getByTestId('filter-systemCollection');
    this.pagination = page.getByTestId('pagination');
    this.rows = this.table.locator('tbody tr');
  }

  async goto(): Promise<void> {
    await this.page.goto(tenantPath('/collections'));
    await waitForContentReady(this.page, this.table.or(this.emptyState));
  }

  async waitForRows(): Promise<void> {
    await waitForContentReady(this.page, this.rows.first());
  }

  /** Cell 0 of every row: the API name (spec R17; the first column is `name`). */
  async names(): Promise<string[]> {
    return (await this.rows.locator('td:nth-child(1)').allTextContents()).map((text) => text.trim());
  }

  /** Clicks the sort button inside the column header (the `th` carries `aria-sort`). */
  async sortBy(column: 'name' | 'createdAt' | 'updatedAt'): Promise<void> {
    await this.page.getByTestId(`header-${column}`).getByRole('button').click();
  }

  row(index: number): Locator {
    return this.page.getByTestId(`row-${index}`);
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
  readonly idPrefixInput: Locator;
  readonly descriptionInput: Locator;
  readonly activeCheckbox: Locator;
  readonly addFieldButton: Locator;
  readonly noFields: Locator;
  readonly fieldsTable: Locator;
  readonly reviewDisplayName: Locator;
  readonly reviewName: Locator;
  readonly reviewIdPrefix: Locator;
  /** (review 2026-11-01, finding 20) The Review step's display-field select. */
  readonly displayFieldSelect: Locator;
  readonly nextButton: Locator;
  readonly backButton: Locator;
  readonly createButton: Locator;
  /**
   * (kn-dev spec p2/04 R15) The Authorization step, between Fields and Review, shown from Phase 2
   * to a caller who may create object grants: one row per profile, `wizard-grant-<flag>-<profile
   * name>` checkboxes named `<profile name>: Read` (Create, Edit, Delete).
   */
  readonly authorizationStep: Locator;

  constructor(private readonly page: Page) {
    this.container = page.getByTestId('collection-wizard-page');
    this.displayNameInput = page.getByTestId('wizard-display-name-input');
    this.nameInput = page.getByTestId('wizard-name-input');
    this.idPrefixInput = page.getByTestId('wizard-id-prefix-input');
    this.descriptionInput = page.getByTestId('wizard-description-input');
    this.activeCheckbox = page.getByTestId('wizard-active-checkbox');
    this.addFieldButton = page.getByTestId('wizard-add-field-button');
    this.noFields = page.getByTestId('wizard-no-fields');
    this.fieldsTable = page.getByTestId('wizard-fields-table');
    this.reviewDisplayName = page.getByTestId('wizard-review-display-name');
    this.reviewName = page.getByTestId('wizard-review-name');
    this.reviewIdPrefix = page.getByTestId('wizard-review-id-prefix');
    this.displayFieldSelect = page.getByTestId('wizard-display-field-select');
    this.nextButton = page.getByTestId('wizard-next-button');
    this.backButton = page.getByTestId('wizard-back-button');
    this.createButton = page.getByTestId('wizard-create-button');
    this.authorizationStep = page.getByTestId('wizard-authorization-step');
  }

  /**
   * Next from Fields to Review: through the Authorization step when it is shown (spec p2/04),
   * granting nothing there. The wizard view keeps every step mounted and hides all but the
   * current one (spec p2/41), so the wait takes the visible one.
   */
  async nextToReview(): Promise<void> {
    await this.nextButton.click();
    await this.reviewName.or(this.authorizationStep).filter({ visible: true }).waitFor();
    if (await this.authorizationStep.isVisible()) {
      await this.nextButton.click();
      await this.reviewName.waitFor();
    }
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

  /**
   * The step whose circle has `aria-current="step"` (1-based). Reference: a CSS class. A click
   * moves the step after a render or a server answer: read it with `expect.poll`.
   */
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

/**
 * The field dialog of the wizard and the collection detail. `type` is a `field-types` `key`:
 * (review 2026-11-01, finding 13) the Type select's option values are the keys, its labels the
 * display names.
 */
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
    this.newButton = page.getByTestId('new-button');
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
    await this.gotoPath(`/app/o/${collection}/new`);
  }

  /** Any route whose page is the form block (`/users/new`, `/collections/<id>/edit`). */
  async gotoPath(path: string): Promise<void> {
    await this.page.goto(tenantPath(path));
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

  /**
   * Opens the record page's Activity section, collapsed and its timeline loaded on open (#740):
   * the default page's side column item (kn-dev spec ops/ui-ledger R23), else the panel below the
   * fields.
   */
  async openActivity(): Promise<void> {
    const item = this.page.getByTestId('kn-accordion-trigger').filter({ hasText: /^Activity$/ });
    const panel = this.page.locator('summary', { hasText: /^Activity$/ });
    await item.or(panel).first().click();
  }

  async delete(): Promise<void> {
    await this.moreActions.click();
    await this.page.getByTestId('delete-button').click();
  }

  /** (review 2026-11-01, finding 19) A record action of the route, from "More actions". */
  async action(name: string | RegExp): Promise<void> {
    await this.moreActions.click();
    await this.page.getByRole('menuitem', { name }).click();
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
