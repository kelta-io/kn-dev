// `kn.view-new` (spec p2/35 R2): asks a display name and a name, and creates an unpublished view.
// The grammar is the server's: a refusal shows at the field.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { Button, ErrorMessage, Field, Input, useT } from '@kn/ui';
import { type FormEvent, type ReactNode, useState } from 'react';
import { EMPTY_DEFINITION } from './model.ts';

export function NewView({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [displayName, setDisplayName] = useState('');
  const [name, setName] = useState('');
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setBusy(true);
    setFailed(false);
    try {
      await api.post('/api/ui-views', {
        data: {
          type: 'ui-views',
          attributes: { name, displayName, area: 'app', published: false, definition: EMPTY_DEFINITION },
        },
      });
      navigation.navigate(String(props.editRoute), { name });
    } catch {
      setFailed(true);
      setBusy(false);
    }
  };
  return (
    <form className="grid max-w-md gap-3" onSubmit={(event) => void submit(event)}>
      <Field id="view-new-display-name" label={t('core.builder.displayName')} required>
        {(aria) => <Input {...aria} value={displayName} onChange={(event) => setDisplayName(event.target.value)} />}
      </Field>
      <Field id="view-new-name" label={t('core.builder.name')} required>
        {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
      </Field>
      {failed ? <ErrorMessage>{t('core.builder.createFailed')}</ErrorMessage> : null}
      <Button type="submit" disabled={busy || name === '' || displayName === ''}>
        {t('core.builder.create')}
      </Button>
    </form>
  );
}
