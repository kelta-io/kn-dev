// The variables of a mail template (kn-dev spec p8/45 R29, R37): what whoever sends it gives. One
// that is a single value is edited here; a list or a group, which only a mail written as HTML can
// print, in the JSON below. A rename follows into the blocks.
import { Button, Icon, Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { ProblemsAt } from '../documents/editors.tsx';
import { CheckField, Labeled } from '../documents/labels.tsx';
import { isObject, type Json, type JsonObject } from '../documents/model.ts';
import {
  isFreeName,
  isRequired,
  newName,
  propertiesOf,
  renameVariable,
  setRequired,
  setVariable,
  typeOf,
  VARIABLE_TYPES,
  type VariableType,
  withType,
} from './mail.ts';

type Change = (next: (now: JsonObject) => JsonObject) => void;

/** A variable's name, taken on when the field is left: each letter would be a rename. */
function NameField({
  name,
  taken,
  onRename,
}: {
  readonly name: string;
  readonly taken: readonly string[];
  readonly onRename: (to: string) => void;
}): ReactNode {
  const t = useT();
  const [typed, setTyped] = useState<string | null>(null);
  const shown = typed ?? name;
  const fits = shown === name || isFreeName(shown, taken);
  return (
    <div className="flex flex-col gap-1">
      <Labeled label={t('setup.documents.name')}>
        <Input
          value={shown}
          maxLength={200}
          aria-invalid={!fits}
          onChange={(event) => setTyped(event.target.value)}
          onBlur={() => {
            if (fits && shown !== name) onRename(shown);
            if (fits) setTyped(null);
          }}
          testId="mail-editor-variable-rename"
        />
      </Labeled>
      {fits ? null : (
        <p role="alert" className="text-danger text-xs">
          {t('setup.mail.nameRule')}
        </p>
      )}
    </div>
  );
}

function VariableRow({
  name,
  schema,
  item,
  change,
}: {
  readonly name: string;
  readonly schema: Json | undefined;
  readonly item: JsonObject;
  readonly change: Change;
}): ReactNode {
  const t = useT();
  const type = typeOf(schema);
  const own = isObject(schema) ? schema : {};
  const taken = Object.keys(propertiesOf(item.variables));
  const set = (member: string, value: Json | undefined) =>
    change((now) => {
      const { [member]: _old, ...rest } = own;
      return setVariable(now, name, value === undefined ? rest : { ...rest, [member]: value });
    });
  return (
    <li
      className="flex flex-wrap items-end gap-3 border-border border-b pb-3"
      data-testid="mail-editor-variable"
      data-name={name}
    >
      <NameField name={name} taken={taken} onRename={(to) => change((now) => renameVariable(now, name, to))} />
      <Labeled label={t('setup.mail.type')}>
        <NativeSelect
          value={type}
          disabled={type === 'other'}
          onChange={(event) =>
            change((now) => setVariable(now, name, withType(own, event.target.value as VariableType)))
          }
          testId="mail-editor-variable-type"
        >
          {VARIABLE_TYPES.map((option) => (
            <option key={option} value={option}>
              {t(`setup.mail.type.${option}`)}
            </option>
          ))}
          {type === 'other' ? <option value="other">{t('setup.mail.type.other')}</option> : null}
        </NativeSelect>
      </Labeled>
      <Labeled label={t('setup.documents.label')}>
        <Input
          value={typeof own.title === 'string' ? own.title : ''}
          maxLength={200}
          onChange={(event) => set('title', event.target.value === '' ? undefined : event.target.value)}
        />
      </Labeled>
      <CheckField
        label={t('setup.mail.required')}
        checked={isRequired(item.variables, name)}
        onCheckedChange={(checked) => change((now) => setRequired(now, name, checked === true))}
      />
      <CheckField
        label={t('setup.mail.secret')}
        checked={own['x-kn-secret'] === true}
        onCheckedChange={(checked) => set('x-kn-secret', checked === true ? true : undefined)}
      />
      <Button
        variant="ghost"
        size="icon"
        aria-label={t('setup.mail.removeVariable', { name })}
        onClick={() => change((now) => setVariable(now, name, undefined))}
      >
        <Icon name="trash" />
      </Button>
      <ProblemsAt path={['variables', 'properties', name]} />
    </li>
  );
}

/** All of the variables as the JSON Schema they are kept as, taken on when it reads as an object. */
function AsJson({ item, change }: { readonly item: JsonObject; readonly change: Change }): ReactNode {
  const t = useT();
  const [typed, setTyped] = useState<string | null>(null);
  const [wrong, setWrong] = useState(false);
  return (
    <details>
      <summary className="cursor-pointer text-sm">{t('setup.mail.variablesJson')}</summary>
      <Textarea
        aria-label={t('setup.mail.variablesJson')}
        className="mt-2 font-mono text-xs"
        rows={12}
        spellCheck={false}
        value={typed ?? JSON.stringify(item.variables ?? {}, null, 2)}
        onChange={(event) => setTyped(event.target.value)}
        onBlur={() => {
          if (typed === null) return;
          try {
            const read: unknown = JSON.parse(typed);
            if (!isObject(read as Json)) throw new SyntaxError('not an object');
            change((now) => ({ ...now, variables: read as JsonObject }));
            setTyped(null);
            setWrong(false);
          } catch {
            setWrong(true);
          }
        }}
        testId="mail-editor-variables-json"
      />
      {wrong ? (
        <p role="alert" className="text-danger text-xs">
          {t('setup.mail.notJson')}
        </p>
      ) : null}
    </details>
  );
}

export function Variables({ item, change }: { readonly item: JsonObject; readonly change: Change }): ReactNode {
  const t = useT();
  const properties = propertiesOf(item.variables);
  const names = Object.keys(properties);
  return (
    <section className="flex flex-col gap-3" data-testid="mail-editor-variables">
      <p className="text-muted-fg text-sm">{t('setup.mail.variablesHint')}</p>
      <ul className="flex flex-col gap-3">
        {names.map((name) => (
          <VariableRow key={name} name={name} schema={properties[name]} item={item} change={change} />
        ))}
      </ul>
      <div>
        <Button
          variant="secondary"
          size="sm"
          onClick={() =>
            change((now) =>
              setVariable(now, newName(Object.keys(propertiesOf(now.variables))), { type: 'string', maxLength: 200 }),
            )
          }
          testId="mail-editor-add-variable"
        >
          <Icon name="plus" />
          {t('setup.mail.addVariable')}
        </Button>
      </div>
      <ProblemsAt path={['variables']} exact />
      <AsJson item={item} change={change} />
    </section>
  );
}
