import { cva, type VariantProps } from 'class-variance-authority';
import { Slot } from 'radix-ui';
import type { ComponentPropsWithRef, ReactNode } from 'react';
import { cn } from './cn.ts';

export const buttonVariants = cva(
  // Kn-dev spec ops/ui-ledger R11: the focus ring is 2 px of `ring` outside a 2 px gap; a busy
  // button (`aria-busy`) shows a spinner over its label and keeps its width.
  'relative inline-flex min-h-6 min-w-6 items-center justify-center gap-2 whitespace-nowrap rounded-md font-medium text-sm transition-[background-color,color,border-color,box-shadow] duration-150 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-50 aria-busy:pointer-events-none aria-busy:text-transparent aria-busy:after:absolute aria-busy:after:size-4 aria-busy:after:animate-spin aria-busy:after:rounded-full aria-busy:after:border-2 aria-busy:after:border-[var(--kn-button-spinner)] aria-busy:after:border-t-transparent aria-busy:after:content-[""]',
  {
    variants: {
      variant: {
        primary:
          'border border-transparent bg-primary text-primary-fg shadow-e1 [--kn-button-spinner:var(--kn-color-primary-fg)] hover:bg-primary-hover',
        secondary:
          'border border-[color-mix(in_srgb,var(--kn-color-input-border)_45%,var(--kn-color-border))] bg-surface text-fg shadow-e1 [--kn-button-spinner:var(--kn-color-fg)] hover:bg-muted',
        ghost: 'text-fg [--kn-button-spinner:var(--kn-color-fg)] hover:bg-accent',
        danger:
          'border border-transparent bg-danger text-danger-fg shadow-e1 [--kn-button-spinner:var(--kn-color-danger-fg)] hover:opacity-90',
        link: 'text-primary [--kn-button-spinner:var(--kn-color-primary)] underline-offset-4 hover:underline',
      },
      size: {
        sm: 'h-[var(--kn-control-height-sm)] px-2.5',
        md: 'h-[var(--kn-control-height)] px-3',
        icon: 'size-[var(--kn-control-height-icon)]',
      },
    },
    defaultVariants: { variant: 'primary', size: 'md' },
  },
);

export interface ButtonProps extends ComponentPropsWithRef<'button'>, VariantProps<typeof buttonVariants> {
  readonly testId?: string | undefined;
  /** Render the child element (a link) with the button's look (Radix Slot). */
  readonly asChild?: boolean;
}

/**
 * A button (shadcn's, on Radix Slot). Keyboard: Enter and Space activate. ARIA: native
 * `button`, `type="button"` unless given; an icon-only button needs `aria-label`.
 */
export function Button({ className, variant, size, asChild = false, testId, type, ...rest }: ButtonProps): ReactNode {
  if (asChild) {
    return <Slot.Root data-testid={testId} className={cn(buttonVariants({ variant, size }), className)} {...rest} />;
  }
  return (
    <button
      data-testid={testId}
      type={type ?? 'button'}
      className={cn(buttonVariants({ variant, size }), className)}
      {...rest}
    />
  );
}
