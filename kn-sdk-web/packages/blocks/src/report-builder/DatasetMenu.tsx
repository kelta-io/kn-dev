/** The data sets of a report (kn-dev spec p11/04 R17): which is open, what it is, and more of them. */
import {
  AlertDialog,
  Button,
  Checkbox,
  Dialog,
  Field,
  Icon,
  Input,
  Label,
  Menu,
  NativeSelect,
  useMessages,
} from '@kn/ui';
import { type ReactNode, useId, useState } from 'react';
import { useBuilder, useBuilderT } from './context.tsx';
import { blocksIn, datasetOf } from './layout.ts';
import {
  addBlend,
  addDataset,
  blendable,
  blendsOf,
  changeDataset,
  copyDataset,
  lostBySwitch,
  MOST,
  matchesOf,
  mayMatch,
  removeDataset,
  switchKind,
} from './model.ts';
import type { BuilderPort } from './port.ts';
import { Choices } from './Start.tsx';
import { headingOf } from './stage.ts';
import { type Dataset, isBlend, isRecords, type Report } from './types.ts';

type Asking = 'add' | 'rename' | 'switch' | 'combine' | null;

/** What a data set is called: its title, its collection's or the checker's name for it. */
export function useDatasetName(): (dataset: Dataset) => string {
  const store = useBuilder();
  const messages = useMessages();
  return (dataset) => {
    const { title } = dataset as { title?: unknown };
    if (typeof title === 'string' && title !== '') return title;
    const named = (title as { $message?: string } | undefined)?.$message;
    const message = named === undefined ? undefined : messages[named];
    const own = typeof message === 'string' ? message : undefined;
    const { collection } = dataset as { collection?: string };
    return (
      own ??
      store.lastChecked?.reading?.find(({ key }) => key === dataset.key)?.title ??
      (collection === undefined ? undefined : store.state.cards.get(collection)?.label) ??
      dataset.key
    );
  };
}

export function DatasetMenu({ port }: { readonly port: BuilderPort }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const nameOf = useDatasetName();
  const [asking, setAsking] = useState<Asking>(null);
  const { dataset, report } = store;
  if (dataset === undefined || report === null) return null;
  const full = report.datasets.length >= MOST.datasets;
  const close = (): void => setAsking(null);
  const kind = isRecords(dataset) ? 'records' : 'groups';

  const copy = (): void => {
    const title = t('blocks.reportBuilder.dataset.copyOf', { name: nameOf(dataset) });
    const made = copyDataset(report, dataset.key, title);
    if (store.attempt(() => made, t('blocks.reportBuilder.dataset.added', { name: title })) && made.key !== undefined) {
      store.added(made.key);
    }
  };
  // Its blocks go with it, in the same step; each is named (R21).
  const remove = (): void => {
    const gone = new Set([dataset.key, ...blendsOf(report, dataset.key)]);
    const blocks = [...blocksIn(store.automatic ? [] : store.blocks)].filter((block) =>
      gone.has(datasetOf(block) ?? ''),
    );
    const names = [
      ...report.datasets.filter(({ key }) => gone.has(key) && key !== dataset.key).map(nameOf),
      ...blocks.map((block) => headingOf(block) ?? t(`blocks.reportBuilder.block.${block.type.replace('kn.', '')}`)),
    ];
    const name = nameOf(dataset);
    if (!store.attempt((now) => removeDataset(now, dataset.key), t('blocks.reportBuilder.removed', { name }))) return;
    if (names.length > 0) {
      store.tell(t('blocks.reportBuilder.removedWith', { name, count: names.length, names: names.join(', ') }));
    }
  };
  const become = (to: 'groups' | 'records'): void => {
    const { collection } = dataset as { collection?: string };
    if (collection === undefined) return;
    void store.read(collection).then((card) => {
      if (card === null) return;
      store.edit((now) => switchKind(now, dataset.key, to, card, t('blocks.reportBuilder.count')), {
        say: t(`blocks.reportBuilder.kind.now.${to}`),
      });
      store.select(null);
    });
  };
  return (
    <div data-testid="kn-report-builder-dataset" className="flex flex-col gap-2">
      <div className="flex items-center gap-1">
        <NativeSelect
          aria-label={t('blocks.reportBuilder.dataset.label')}
          testId="kn-report-builder-dataset-select"
          value={dataset.key}
          onChange={(event) => store.show(event.target.value)}
        >
          {report.datasets.map((one) => (
            <option key={one.key} value={one.key}>
              {nameOf(one)}
            </option>
          ))}
        </NativeSelect>
        <Menu
          testId="kn-report-builder-dataset-menu"
          trigger={
            <Button size="icon" variant="ghost" aria-label={t('blocks.reportBuilder.dataset.menu')}>
              <Icon name="ellipsis" />
            </Button>
          }
          items={[
            {
              key: 'add',
              label: t('blocks.reportBuilder.dataset.add'),
              icon: 'plus',
              disabled: full,
              movesFocus: true,
              onSelect: () => setAsking('add'),
            },
            {
              key: 'combine',
              label: t('blocks.reportBuilder.combine.title'),
              icon: 'layers',
              disabled: full,
              movesFocus: blendable(report).length > 1,
              onSelect: () => {
                if (blendable(report).length > 1) setAsking('combine');
                else store.warn(t('blocks.reportBuilder.combine.needs'));
              },
            },
            {
              key: 'rename',
              label: t('blocks.reportBuilder.dataset.rename'),
              icon: 'pencil',
              movesFocus: true,
              onSelect: () => setAsking('rename'),
            },
            {
              key: 'copy',
              label: t('blocks.reportBuilder.dataset.copy'),
              icon: 'copy',
              disabled: full,
              onSelect: copy,
            },
            {
              key: 'remove',
              label: t('blocks.reportBuilder.dataset.remove'),
              icon: 'trash',
              tone: 'danger',
              disabled: report.datasets.length < 2,
              onSelect: remove,
            },
          ]}
        />
      </div>
      {isBlend(dataset) ? null : (
        <NativeSelect
          aria-label={t('blocks.reportBuilder.kind.label')}
          testId="kn-report-builder-kind"
          value={kind}
          onChange={(event) => {
            const to = event.target.value as 'groups' | 'records';
            if (to === kind) return;
            if (lostBySwitch(dataset).length > 0) setAsking('switch');
            else become(to);
          }}
        >
          <option value="groups">{t('blocks.reportBuilder.kind.groups')}</option>
          <option value="records">{t('blocks.reportBuilder.kind.records')}</option>
        </NativeSelect>
      )}
      <AlertDialog
        open={asking === 'switch'}
        onOpenChange={(open) => {
          if (!open) close();
        }}
        testId="kn-report-builder-switch"
        title={t(`blocks.reportBuilder.kind.to.${kind === 'groups' ? 'records' : 'groups'}`)}
        description={t('blocks.reportBuilder.kind.lost', {
          shelves: lostBySwitch(dataset)
            .map((shelf) => t(`blocks.reportBuilder.shelf.${shelf}`))
            .join(', '),
        })}
        confirmLabel={t('blocks.reportBuilder.kind.switch')}
        cancelLabel={t('blocks.reportBuilder.cancel')}
        onConfirm={() => {
          close();
          become(kind === 'groups' ? 'records' : 'groups');
        }}
      />
      {asking === 'rename' ? <Rename dataset={dataset} name={nameOf(dataset)} onClose={close} /> : null}
      {asking === 'combine' ? <Combine report={report} nameOf={nameOf} onClose={close} /> : null}
      {asking === 'add' ? <Add port={port} report={report} onClose={close} /> : null}
    </div>
  );
}

interface DialogProps {
  readonly onClose: () => void;
}

function Rename({
  dataset,
  name,
  onClose,
}: DialogProps & { readonly dataset: Dataset; readonly name: string }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const [title, setTitle] = useState(name);
  const save = (): void => {
    const next = title.trim();
    store.edit((report) => changeDataset(report, dataset.key, { title: next === '' ? undefined : next }));
    onClose();
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={t('blocks.reportBuilder.dataset.rename')}
      testId="kn-report-builder-rename"
      size="sm"
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t('blocks.reportBuilder.cancel')}
          </Button>
          <Button onClick={save}>{t('blocks.reportBuilder.dataset.renamed')}</Button>
        </>
      }
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          save();
        }}
      >
        <Field id={id} label={t('blocks.reportBuilder.title')}>
          {(aria) => (
            <Input {...aria} maxLength={200} value={title} onChange={(event) => setTitle(event.target.value)} />
          )}
        </Field>
      </form>
    </Dialog>
  );
}

function Add({
  port,
  report,
  onClose,
}: DialogProps & { readonly port: BuilderPort; readonly report: Report }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const add = (start: Report | null, name: string): void => {
    onClose();
    if (start === null) {
      store.warn(t('blocks.reportBuilder.start.gone'));
      return;
    }
    const made = addDataset(store.report ?? report, start);
    if (store.attempt(() => made, t('blocks.reportBuilder.dataset.added', { name })) && made.key !== undefined) {
      store.added(made.key);
    }
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={t('blocks.reportBuilder.dataset.add')}
      testId="kn-report-builder-add-dataset"
      size="lg"
    >
      <Choices
        port={port}
        onChoose={(choice, start) => {
          start().then(
            (definition) => add(definition, choice.label),
            () => {
              onClose();
              store.warn(t('blocks.reportBuilder.start.failed'));
            },
          );
        }}
      />
    </Dialog>
  );
}

function Combine({
  report,
  nameOf,
  onClose,
}: DialogProps & { readonly report: Report; readonly nameOf: (dataset: Dataset) => string }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const id = useId();
  const offered = blendable(report);
  const [of, setOf] = useState<readonly string[]>(offered.slice(0, 2).map(({ key }) => key));
  const [all, setAll] = useState(true);
  /** What the person matched by hand: a row of the first data set, by the other data set. */
  const [own, setOwn] = useState<Readonly<Record<string, string>>>({});
  const shapes = store.lastChecked?.datasets ?? [];
  const [first = '', ...others] = of;
  const suggested = of.length < 2 ? [] : matchesOf(report, shapes, of);
  const rows = shapes.find(({ key }) => key === first)?.rowKeys ?? [];
  const on = rows.flatMap((row) => {
    const keys = others.map(
      (other, place) =>
        own[`${row.key}:${other}`] ?? suggested.find((match) => match.keys[0] === row.key)?.keys[place + 1] ?? '',
    );
    return keys.includes('') ? [] : [[row.key, ...keys]];
  });
  // Each row key is matched once.
  const twice = others.some((_, place) => new Set(on.map((match) => match[place + 1])).size < on.length);
  const title = of
    .map((key) => report.datasets.find((one) => one.key === key))
    .flatMap((dataset) => (dataset === undefined ? [] : [nameOf(dataset)]))
    .join(', ');
  const ready = of.length >= 2 && of.length <= 4 && on.length > 0 && on.length <= 4 && !twice;
  const create = (): void => {
    const made = addBlend(report, of, on, all ? 'all' : 'first', title);
    if (store.attempt(() => made, t('blocks.reportBuilder.dataset.added', { name: title })) && made.key !== undefined) {
      store.added(made.key);
    }
    onClose();
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={t('blocks.reportBuilder.combine.title')}
      description={t('blocks.reportBuilder.combine.description')}
      testId="kn-report-builder-combine"
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t('blocks.reportBuilder.cancel')}
          </Button>
          <Button testId="kn-report-builder-combine-create" disabled={!ready} onClick={create}>
            {t('blocks.reportBuilder.combine.create')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        <fieldset className="m-0 flex flex-col gap-1.5 border-0 p-0">
          <legend className="mb-1 font-medium text-sm">{t('blocks.reportBuilder.combine.which')}</legend>
          {offered.map((dataset) => (
            <div key={dataset.key} className="flex items-center gap-2">
              <Checkbox
                id={`${id}-${dataset.key}`}
                checked={of.includes(dataset.key)}
                disabled={!of.includes(dataset.key) && of.length >= 4}
                onCheckedChange={(checked) =>
                  setOf(checked === true ? [...of, dataset.key] : of.filter((key) => key !== dataset.key))
                }
              />
              <Label htmlFor={`${id}-${dataset.key}`}>{nameOf(dataset)}</Label>
            </div>
          ))}
        </fieldset>
        {of.length < 2 ? null : (
          <fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
            <legend className="mb-1 font-medium text-sm">{t('blocks.reportBuilder.combine.on')}</legend>
            {rows.map((row) => (
              <div key={row.key} className="flex flex-wrap items-center gap-2 text-sm">
                <span className="min-w-24">{row.label}</span>
                {others.map((other, place) => {
                  const fits = mayMatch(shapes, first, row.key, other);
                  const dataset = report.datasets.find((one) => one.key === other);
                  return (
                    <NativeSelect
                      key={other}
                      aria-label={t('blocks.reportBuilder.combine.match', {
                        name: row.label,
                        dataset: dataset === undefined ? other : nameOf(dataset),
                      })}
                      testId="kn-report-builder-match"
                      value={
                        own[`${row.key}:${other}`] ??
                        suggested.find((match) => match.keys[0] === row.key)?.keys[place + 1] ??
                        ''
                      }
                      onChange={(event) => setOwn({ ...own, [`${row.key}:${other}`]: event.target.value })}
                    >
                      <option value="">{t('blocks.reportBuilder.combine.not')}</option>
                      {fits.map(({ key, label }) => (
                        <option key={key} value={key}>
                          {label}
                        </option>
                      ))}
                    </NativeSelect>
                  );
                })}
              </div>
            ))}
            {on.length === 0 ? (
              <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.combine.nothing')}</p>
            ) : null}
            {twice ? <p className="m-0 text-danger text-sm">{t('blocks.reportBuilder.combine.twice')}</p> : null}
          </fieldset>
        )}
        <div className="flex items-center gap-2">
          <Checkbox id={`${id}-all`} checked={all} onCheckedChange={(checked) => setAll(checked === true)} />
          <Label htmlFor={`${id}-all`}>{t('blocks.reportBuilder.combine.keep')}</Label>
        </div>
      </div>
    </Dialog>
  );
}
