// The working draft of `kn.collection-wizard` (spec p2/41 → Pages and chrome become blocks): held in block
// context, as p2/34 R4 holds a record, because a view's typed `state` is not a form store. Nothing in
// it is bindable. The children of its steps (`kn.collection-basics`, `kn.field-list-editor` and
// `kn.grant-matrix` in draft mode, `kn.collection-review`) read and change it here, and each child
// reports whether its part of the current step is valid, which is what Next checks.
import { createContext, useContext, useEffect } from 'react';
import type { FieldDraft } from '../../../core/fields.ts';
import type { Flags } from '../../../core/profiles/grants.ts';
import { type Basics, type DefineErrors, EMPTY_BASICS, NO_DEFINE_ERRORS, suggestPrefix } from './steps.ts';

/** A profile given access in the draft: its name as the server returned it, and the flags. */
export interface DraftGrant {
  readonly name: string;
  readonly flags: Flags;
}

/** What a collection's wizard collects; plain data, so the host can keep it across a close. */
export interface CollectionDraft {
  readonly basics: Basics;
  /** The user has tried to leave the basics: its client checks show. */
  readonly touched: boolean;
  readonly template: string;
  readonly fields: readonly FieldDraft[];
  readonly displayField: string | null;
  /** By profile id; present once a grant step has mounted. */
  readonly grants?: Readonly<Record<string, DraftGrant>>;
  /** A refused create's errors, at their inputs and rows. */
  readonly errors: DefineErrors;
}

export const EMPTY_DRAFT: CollectionDraft = {
  basics: EMPTY_BASICS,
  touched: false,
  template: 'custom',
  fields: [],
  displayField: null,
  errors: NO_DEFINE_ERRORS,
};

/** A draft a host kept, or the empty one: a value of another shape starts over. */
export function draftOf(value: unknown): CollectionDraft {
  if (typeof value !== 'object' || value === null) {
    return EMPTY_DRAFT;
  }
  const draft = value as Partial<CollectionDraft>;
  if (
    typeof draft.basics !== 'object' ||
    draft.basics === null ||
    typeof draft.basics.name !== 'string' ||
    !Array.isArray(draft.fields)
  ) {
    return EMPTY_DRAFT;
  }
  const basics = { ...EMPTY_BASICS, ...draft.basics };
  const hasPrefix = typeof draft.basics.idPrefix === 'string';
  return {
    ...EMPTY_DRAFT,
    ...draft,
    basics: {
      ...basics,
      idPrefix: hasPrefix ? basics.idPrefix : suggestPrefix(basics.name),
      prefixEdited: hasPrefix && (draft.basics.prefixEdited ?? true),
    },
  };
}

export interface WizardValue {
  readonly draft: CollectionDraft;
  update(change: (draft: CollectionDraft) => CollectionDraft): void;
  /** Takes a step in order; returns its removal. */
  register(id: string, title: string): () => void;
  /** The node id of the step on screen. */
  readonly current: string | undefined;
  /** A child of step `step` says whether its part is valid. */
  report(step: string, child: string, valid: boolean): void;
}

export const WizardContext = createContext<WizardValue | null>(null);

/** The wizard's draft, or null outside a wizard (the record mode of a block). */
export function useWizard(): WizardValue | null {
  return useContext(WizardContext);
}

/** The step a child stands in. */
export const StepContext = createContext<string | null>(null);

/** Reports this child's validity to its step while it is mounted; outside a step it does nothing. */
export function useStepValidity(child: string, valid: boolean): void {
  const wizard = useWizard();
  const step = useContext(StepContext);
  useEffect(() => {
    if (wizard === null || step === null) {
      return;
    }
    wizard.report(step, child, valid);
    return () => wizard.report(step, child, true);
  }, [wizard, step, child, valid]);
}
