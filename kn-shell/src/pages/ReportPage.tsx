// The page of a saved report (kn-dev spec p11/02 R34, route `core.app.report`, `/app/reports/:id`)
// and of a draft one (kn-dev spec p11/03 R41, `core.app.report-draft`, `/app/report-drafts/:id`): a
// route row names `id` or `draft`. The core reads it, runs it and draws it; this page opens its
// session and gives it the address, whose `p.<key>` parameters are the report's parameters.
import { CoreView, ViewNotFound } from '@kn/blocks/view-runtime';
import { type ReactNode, useMemo } from 'react';
import { SafeModeLink } from '../chrome/safeMode.tsx';
import { useAddressWriter } from '../router/address.ts';
import { type PageProps, text } from '../router/params.ts';
import { withShellBlocks } from '../views/shellBlocks.tsx';
import { useAddressQuery } from './ViewPage.tsx';

export function ReportPage(props: PageProps): ReactNode {
  const id = text(props.id);
  const draft = text(props.draft);
  const registry = useMemo(() => withShellBlocks(), []);
  const query = useAddressQuery();
  const writeAddress = useAddressWriter();
  const reportPage = id !== null ? { id } : draft !== null ? { draft } : null;
  if (reportPage === null) return <ViewNotFound />;
  return (
    <CoreView
      key={id ?? draft}
      target={{ reportPage, query }}
      onQuery={writeAddress}
      options={{ area: 'app', page: true }}
      registry={registry}
      refused={<SafeModeLink />}
    />
  );
}
