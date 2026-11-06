/**
 * Draft P2/36 packages page. The page does not exist: these titles are the required cases of
 * spec R23, R24 and C6, written as `test.fixme` so they list and never pass by accident.
 */
import { test } from '@playwright/test';
import { forSlice } from '../support/slices';

test.describe('the packages page', forSlice('p2/36'), () => {
  test.fixme('an upload shows the plan with destructive steps and conflicts apart', async () => {});
  test.fixme('a destructive plan needs an explicit tick', async () => {});
  test.fixme('apply is impossible while the plan is stale or blocked', async () => {});
  test.fixme('the seed checkbox skips the seeds', async () => {});
  test.fixme('a failed apply shows its error and history shows the row', async () => {});
  test.fixme('export packs a bundle in the browser with no seeds', async () => {});
});
