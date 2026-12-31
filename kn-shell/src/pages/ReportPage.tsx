// The page of a saved report (kn-dev spec p11/02 R34): route `core.app.report`, `/app/reports/:id`.
// The core reads the report, runs it and draws it; this page opens its session and gives it the
// address, whose `p.<key>` parameters are the report's parameters.
import { CoreView, ViewNotFound } from '@kn/blocks/view-runtime';
import { type ReactNode, useMemo } from 'react';
import { SafeModeLink } from '../chrome/safeMode.tsx';
import { useAddressWriter } from '../router/address.ts';
import { type PageProps, text } from '../router/params.ts';
import { withShellBlocks } from '../views/shellBlocks.tsx';
import { useAddressQuery } from './ViewPage.tsx';

export function ReportPage(props: PageProps): ReactNode {
  const id = text(props.id);
  const registry = useMemo(() => withShellBlocks(), []);
  const query = useAddressQuery();
  const writeAddress = useAddressWriter();
  if (id === null) return <ViewNotFound />;
  return (
    <CoreView
      key={id}
      target={{ reportPage: { id }, query }}
      onQuery={writeAddress}
      options={{ area: 'app', page: true }}
      registry={registry}
      refused={<SafeModeLink />}
    />
  );
}
