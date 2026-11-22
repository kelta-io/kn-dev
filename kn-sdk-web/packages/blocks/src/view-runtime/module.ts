/**
 * The view runtime's `module` adapter (kn-dev spec p6/06 C15): an `invoke` with `adapter: "module"`
 * and `operation` a direct action's tool key `<moduleId>.<key>` is one
 * `POST /api/module-action-calls` (spec p5/16 C4) as the signed-in user. Input members
 * `collection` and `id` together name the call's `record`; every other member is a parameter.
 *
 * - Each run sends a fresh `idempotencyKey`: one click is one call.
 * - `outcome: output`: the page's sources and lists read again, and the action list goes on.
 * - `outcome: error`: the list stops and the page shows `module.<moduleId>.errors.<name>`, else
 *   `blocks.view.moduleError` naming the error.
 * - A `404` (no such action, or the caller may not call it) is `VIEW_ADAPTER_UNAVAILABLE`; any
 *   other failure `VIEW_ACTION_FAILED`. Nothing is retried, and no failure offers Retry: the user
 *   runs the action again, as a new call.
 *
 * The host registers it: `adapters={{ module: createModuleAdapter() }}`. The controller asks it
 * only for operations whose first segment is not first-party (`kn`, `shell`, `core`).
 */
import { isApiError } from '@kn/sdk';
import { type ActionFailure, ViewActionRefusal, type ViewAdapter, type ViewModuleAdapter } from './controller.ts';
import { isRecord } from './values.ts';

/** The `@kn/blocks` message shown when the module has no copy for its error; `{name}` is the error's. */
export const MODULE_ERROR_MESSAGE = 'blocks.view.moduleError';

const refuse = (failure: ActionFailure): ViewActionRefusal => new ViewActionRefusal(failure);
const FAILED = { code: 'VIEW_ACTION_FAILED', retryable: false } as const;

interface CallAnswer {
  readonly data?: { readonly attributes?: Readonly<Record<string, unknown>> };
}

/** The call's document, or a refusal: a call never guesses at a record. */
function callBody(action: string, input: Readonly<Record<string, unknown>>): unknown {
  const { collection, id, ...parameters } = input;
  const named = (value: unknown): value is string => typeof value === 'string' && value !== '';
  if ((collection !== undefined || id !== undefined) && !(named(collection) && named(id))) {
    throw refuse(FAILED);
  }
  return {
    data: {
      type: 'module-action-calls',
      attributes: { action, parameters, idempotencyKey: crypto.randomUUID() },
      ...(named(collection) && named(id) ? { relationships: { record: { data: { type: collection, id } } } } : {}),
    },
  };
}

function call(action: string): ViewAdapter {
  const moduleId = action.slice(0, action.indexOf('.'));
  return async (input, { client, reread }) => {
    const body = callBody(action, input);
    let answer: CallAnswer;
    try {
      // A write is never retried by the client; the fresh key keeps one click one call.
      answer = (await client.post<CallAnswer>('/api/module-action-calls', body)).data;
    } catch (error) {
      throw refuse(
        isApiError(error) && error.status === 404 ? { code: 'VIEW_ADAPTER_UNAVAILABLE', retryable: false } : FAILED,
      );
    }
    const attributes = answer?.data?.attributes ?? {};
    if (attributes.outcome === 'output') {
      reread();
      return undefined;
    }
    const name = isRecord(attributes.error) ? attributes.error.name : undefined;
    if (attributes.outcome !== 'error' || typeof name !== 'string' || name === '') {
      throw refuse(FAILED);
    }
    throw refuse({
      ...FAILED,
      message: { key: `module.${moduleId}.errors.${name}`, fallback: MODULE_ERROR_MESSAGE, values: { name } },
    });
  };
}

/** The `module` adapter, for `ViewRuntime`'s `adapters.module`: every operation is a direct action's key. */
export function createModuleAdapter(): ViewModuleAdapter {
  return (operation) => (operation.includes('.') ? call(operation) : undefined);
}
