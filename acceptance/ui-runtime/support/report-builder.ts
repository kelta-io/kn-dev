/** Kn-dev spec p11/04: the parts of the report builder the cases of its two screens share. */
import type { Locator, Page } from '@playwright/test';
import type { OwnedCollection } from './config';
import { expect, type Json } from './runtime';
import { shellPath } from './routing';

const part = (name: string) => `kn-report-builder-${name}`;

export class Builder {
  constructor(readonly page: Page) {}

  part(name: string): Locator { return this.page.getByTestId(part(name)); }
  field(path: string): Locator { return this.page.locator(`[data-testid="${part('field')}"][data-field="${path}"]`); }
  chips(shelf: string): Locator { return this.part(`shelf-${shelf}`).getByTestId(part('chip')); }
  outline(): Locator { return this.part('outline').getByTestId(part('outline-item')); }
  block(type: string): Locator { return this.page.locator(`[data-testid="${part('block')}"][data-block="${type}"]`); }

  async opened(): Promise<void> { await expect(this.part('data-screen')).toBeVisible({ timeout: 30_000 }); }
  async layout(): Promise<void> {
    await this.page.getByRole('tab', { name: 'Layout' }).click();
    await expect(this.part('layout-screen')).toBeVisible();
  }

  /** What the last finished run drew, once it is the present definition's. */
  async settled(): Promise<Locator> {
    await expect(this.part('result')).toHaveAttribute('data-current', 'true', { timeout: 30_000 });
    return this.part('result');
  }

  async said(text: string | RegExp): Promise<void> { await expect(this.part('said')).toContainText(text); }
  async status(text: string | RegExp): Promise<void> { await expect(this.part('status')).toHaveText(text); }
  async save(): Promise<void> {
    await this.part('save').click();
    await this.status(/^Saved/);
  }
}

/** Edit, on a saved report's page. */
export const editButton = (page: Page): Locator => page.locator('[data-testid="kn-report-action"][data-key="edit"]');
export const newReport = (query = ''): string => shellPath(`/app/reports/new${query}`);
export const editReport = (id: string, query = ''): string => shellPath(`/app/reports/${id}/edit${query}`);

/** The size of the deals by region: no parameter, no layout. */
export function bySize(deals: OwnedCollection, more: Json = {}): Json {
  return {
    schemaVersion: 1,
    datasets: [{
      key: 'deals', title: 'Deals by region', collection: deals.name,
      rows: [{ key: 'region', field: 'region' }], values: [{ key: 'size', fn: 'sum', field: 'size', label: 'Size' }], totals: ['rows'], ...more,
    }],
  };
}
