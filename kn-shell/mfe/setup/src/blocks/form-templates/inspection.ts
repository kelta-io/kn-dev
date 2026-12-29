// Core's reading of a form template's PDF (kn-dev spec p6/17 R27, R37): its pages' sizes, its form
// fields and page images. The shell never opens the PDF itself. An answer depends on the PDF
// alone, so it is kept under the PDF's fingerprint; page images are asked for one at a time.
import type { ApiClient } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { type QueryClient, queryOptions, useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';
import { FORM_INSPECTIONS } from '../../api.ts';
import type { PreviewPage } from '../documents/Preview.tsx';
import { fingerprint, type Inspection } from './model.ts';

interface Answer extends Inspection {
  readonly pages: readonly PreviewPage[];
}

const inspectionQuery = (api: ApiClient, source: string, id: string, page: number) =>
  queryOptions({
    queryKey: ['form-editor', 'inspection', id, page],
    queryFn: async ({ signal }) =>
      (
        await api.post<{ readonly data: { readonly attributes: Answer } }>(
          `/api/${FORM_INSPECTIONS}`,
          { data: { type: FORM_INSPECTIONS, attributes: { source, pages: [page] } } },
          { signal },
        )
      ).data.data.attributes,
    staleTime: Number.POSITIVE_INFINITY,
    refetchOnWindowFocus: false,
    retry: false,
  });

/** The PDF's sizes and fields, with its first page's image: a refusal throws core's error. */
export const inspect = (client: QueryClient, api: ApiClient, source: string): Promise<Answer> =>
  client.fetchQuery(inspectionQuery(api, source, fingerprint(source), 1));

/** The inspection of `source` and the image of `page`. */
export function useInspection(source: string, page: number) {
  const api = useApi();
  const id = useMemo(() => fingerprint(source), [source]);
  const first = useQuery({ ...inspectionQuery(api, source, id, 1), enabled: source !== '' });
  const pageCount = first.data?.pageCount ?? 1;
  const shown = useQuery({
    ...inspectionQuery(api, source, id, page),
    enabled: source !== '' && first.isSuccess && page <= pageCount,
  });
  return {
    inspection: first.data,
    image: shown.data?.pages.find((entry) => entry.number === page),
    error: first.error ?? shown.error,
    retry: () => void (first.isError ? first.refetch() : shown.refetch()),
  };
}
