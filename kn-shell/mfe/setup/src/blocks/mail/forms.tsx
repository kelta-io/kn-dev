// The forms of a mail's own blocks and inlines (kn-dev spec p8/45 R28, R32, R33): a button, a
// picture at a public address, a condition on one variable, a link and a variable. A name is picked
// from the template's variables, never typed.
import { Input, NativeSelect, useT } from '@kn/ui';
import { createContext, type ReactNode, useContext } from 'react';
import { type NodeFormProps, NumberInput, useEditor } from '../documents/editors.tsx';
import { Labeled } from '../documents/labels.tsx';
import { isObject, type Json, type Path } from '../documents/model.ts';
import { addresses, printable, propertiesOf, typeOf } from './mail.ts';

/** The template's `variables`, for the forms of its blocks. */
export const MailVariables = createContext<Json | undefined>(undefined);

const textOf = (value: Json | undefined): string => (typeof value === 'string' ? value : '');

function NameSelect({
  label,
  value,
  names,
  onChange,
  testId,
}: {
  readonly label: string;
  readonly value: string;
  readonly names: readonly string[];
  readonly onChange: (name: string) => void;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  return (
    <Labeled label={label}>
      <NativeSelect value={value} onChange={(event) => onChange(event.target.value)} testId={testId}>
        <option value="">{t('setup.documents.choose')}</option>
        {value !== '' && !names.includes(value) ? <option value={value}>{value}</option> : null}
        {names.map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </NativeSelect>
    </Labeled>
  );
}

/** A value that is typed, or a variable's. */
function TypedOrVariable({
  label,
  path,
  value,
  names,
  testId,
}: {
  readonly label: string;
  readonly path: Path;
  readonly value: Json | undefined;
  readonly names: readonly string[];
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const named = isObject(value);
  return (
    <div className="flex flex-wrap items-end gap-2">
      <Labeled label={label}>
        <NativeSelect
          value={named ? 'variable' : 'typed'}
          onChange={(event) => update(path, event.target.value === 'variable' ? { variable: '' } : '')}
          testId={`${testId}-kind`}
        >
          <option value="typed">{t('setup.mail.typed')}</option>
          <option value="variable">{t('setup.documents.inline.variable')}</option>
        </NativeSelect>
      </Labeled>
      {named ? (
        <NameSelect
          label={t('setup.mail.variable')}
          value={textOf(value.variable)}
          names={names}
          onChange={(name) => update(path, { variable: name })}
          testId={`${testId}-variable`}
        />
      ) : (
        <Input
          aria-label={label}
          value={textOf(value)}
          maxLength={2048}
          onChange={(event) => update(path, event.target.value)}
          testId={testId}
        />
      )}
    </div>
  );
}

function Address({ node, path }: NodeFormProps): ReactNode {
  const t = useT();
  return (
    <TypedOrVariable
      label={t('setup.mail.address')}
      path={[...path, 'href']}
      value={node.href}
      names={addresses(useContext(MailVariables))}
      testId="mail-editor-address"
    />
  );
}

function ButtonForm(props: NodeFormProps): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const { node, path } = props;
  return (
    <>
      <Labeled label={t('setup.mail.buttonLabel')}>
        <Input
          value={textOf(node.label)}
          maxLength={200}
          onChange={(event) => update([...path, 'label'], event.target.value)}
          testId="mail-editor-button-label"
        />
      </Labeled>
      <Address {...props} />
    </>
  );
}

function LinkForm(props: NodeFormProps): ReactNode {
  const t = useT();
  const { node, path } = props;
  const names = printable(useContext(MailVariables));
  return (
    <>
      <TypedOrVariable
        label={t('setup.mail.linkText')}
        path={[...path, 'text']}
        value={node.text}
        names={names}
        testId="mail-editor-link-text"
      />
      <Address {...props} />
    </>
  );
}

function ImageForm({ node, path }: NodeFormProps): ReactNode {
  const t = useT();
  const { update } = useEditor();
  return (
    <>
      <Labeled label={t('setup.mail.imageAddress')}>
        <Input
          value={textOf(node.src)}
          maxLength={2048}
          onChange={(event) => update([...path, 'src'], event.target.value)}
          testId="mail-editor-image-src"
        />
      </Labeled>
      <Labeled label={t('setup.mail.imageAlt')}>
        <Input
          value={textOf(node.alt)}
          maxLength={500}
          onChange={(event) => update([...path, 'alt'], event.target.value)}
          testId="mail-editor-image-alt"
        />
      </Labeled>
      <NumberInput
        label={t('setup.mail.imageWidth')}
        value={node.width}
        min={1}
        max={600}
        step={1}
        onChange={(next) => update([...path, 'width'], next)}
      />
    </>
  );
}

function VariableForm({ node, path }: NodeFormProps): ReactNode {
  const t = useT();
  const { update } = useEditor();
  return (
    <>
      <NameSelect
        label={t('setup.mail.variable')}
        value={textOf(node.name)}
        names={printable(useContext(MailVariables))}
        onChange={(name) => update([...path, 'name'], name)}
        testId="mail-editor-variable-name"
      />
      <Labeled label={t('setup.mail.fallback')}>
        <Input
          value={textOf(node.fallback)}
          maxLength={1000}
          onChange={(event) =>
            update([...path, 'fallback'], event.target.value === '' ? undefined : event.target.value)
          }
          testId="mail-editor-fallback"
        />
      </Labeled>
    </>
  );
}

/** What a comparison starts from, by the variable's type. */
const firstValue = (type: string): Json => (type === 'boolean' ? true : type === 'text' || type === 'uri' ? '' : 0);

function IfForm({ node, path }: NodeFormProps): ReactNode {
  const t = useT();
  const { update } = useEditor();
  const variables = useContext(MailVariables);
  const when = isObject(node.when) ? node.when : {};
  const name = textOf(when.variable);
  const declared = typeOf(propertiesOf(variables)[name]);
  const type = declared === 'other' ? 'text' : declared;
  const compares = when.equals !== undefined;
  const at = [...path, 'when'];
  const equals = (value: Json) => update(at, { variable: name, equals: value });
  return (
    <>
      <NameSelect
        label={t('setup.mail.variable')}
        value={name}
        names={printable(variables)}
        onChange={(next) => update(at, { variable: next })}
        testId="mail-editor-if-variable"
      />
      <Labeled label={t('setup.documents.operator')}>
        <NativeSelect
          value={compares ? 'equals' : 'present'}
          onChange={(event) =>
            event.target.value === 'equals' ? equals(firstValue(type)) : update(at, { variable: name })
          }
          testId="mail-editor-if-test"
        >
          <option value="present">{t(type === 'boolean' ? 'setup.mail.isYes' : 'setup.mail.isThere')}</option>
          <option value="equals">{t('setup.documents.op.eq')}</option>
        </NativeSelect>
      </Labeled>
      {!compares ? null : type === 'boolean' ? (
        <Labeled label={t('setup.documents.value')}>
          <NativeSelect
            value={String(when.equals)}
            onChange={(event) => equals(event.target.value === 'true')}
            testId="mail-editor-if-value"
          >
            <option value="true">{t('setup.documents.yes')}</option>
            <option value="false">{t('setup.documents.no')}</option>
          </NativeSelect>
        </Labeled>
      ) : type === 'text' || type === 'uri' ? (
        <Labeled label={t('setup.documents.value')}>
          <Input
            value={String(when.equals ?? '')}
            maxLength={100}
            onChange={(event) => equals(event.target.value)}
            testId="mail-editor-if-value"
          />
        </Labeled>
      ) : (
        <NumberInput
          label={t('setup.documents.value')}
          value={when.equals}
          min={0}
          max={Number.MAX_SAFE_INTEGER}
          onChange={(next) => equals(next ?? 0)}
        />
      )}
    </>
  );
}

export const MAIL_FORMS = {
  button: ButtonForm,
  image: ImageForm,
  if: IfForm,
  link: LinkForm,
  variable: VariableForm,
} as const;
