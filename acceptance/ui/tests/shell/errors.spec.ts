/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 Errors, R29, C17, C18).
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { expect, requireSlices, tenantPath, test } from '../../support/ui';
import { RecordListPage } from '../../support/pages';

test.describe('Error states', () => {
  requireSlices('07');

  test('a failing list shows error-message with the request id and Retry', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true});
    const pattern = new RegExp(`/api/${collection.name}(\\?|$)`);
    await page.route(pattern, (route) =>
      route.request().method() === 'GET'
        ? route.fulfill({
            status: 500,
            headers: { 'X-Request-Id': 'acc-p111-request-id' },
            contentType: 'application/vnd.api+json',
            // The record core reads the request ID from the JSON:API error body (p1/08 R31).
            body: JSON.stringify({
              jsonapi: { version: '1.1' },
              errors: [{ status: '500', code: 'INTERNAL_ERROR', title: 'Internal Server Error',
                detail: 'Something went wrong', meta: { requestId: 'acc-p111-request-id', path: new URL(route.request().url()).pathname } }],
            }),
          })
        : route.continue(),
    );

    await page.goto(tenantPath(`/app/o/${collection.name}`));

    const error = page.getByTestId('error-message');
    await expect(error).toBeVisible();
    await expect(error).toContainText('acc-p111-request-id');
    await expect(error).toHaveAttribute('role', 'alert');
    // No spinner left behind (spec R29).
    await expect(page.locator('[aria-busy="true"]')).toHaveCount(0);

    await page.unroute(pattern);
    await error.getByRole('button', { name: /retry|try again/i }).click();
    const list = RecordListPage.app(page, collection.name);
    await expect(list.table.or(list.emptyState)).toBeVisible();
    await expect(page.getByTestId('error-message')).toHaveCount(0);
  });
});
