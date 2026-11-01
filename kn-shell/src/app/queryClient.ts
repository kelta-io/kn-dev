// One QueryClient per workspace (spec p1/11 → HTTP client). The API client already retries a
// `503` read (at most 3 times, never a write), so the query layer never retries: no double
// retries, and never a retry of a 4xx.
import { QueryClient } from '@tanstack/react-query';

export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
}
