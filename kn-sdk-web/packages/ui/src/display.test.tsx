import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { Avatar, Badge, EmptyState, initialsOf, LiveRegion, Skeleton, Surface } from './display.tsx';

describe('display primitives', () => {
  it('shows initials behind an avatar named by the person', () => {
    expect(initialsOf('Sam Rivera')).toBe('SR');
    expect(initialsOf('alex@example.com')).toBe('AE');
    expect(initialsOf('  ')).toBe('');
    render(<Avatar name="Sam Rivera" />);
    expect(screen.getByRole('img', { name: 'Sam Rivera' })).toHaveTextContent('SR');
  });

  it('renders a card, a badge and a decorative skeleton', () => {
    render(
      <>
        <Surface testId="card">Body</Surface>
        <Badge tone="success" testId="badge">
          Active
        </Badge>
        <Skeleton testId="skeleton" />
      </>,
    );
    expect(screen.getByTestId('card')).toHaveTextContent('Body');
    // Kn-dev spec ops/ui-ledger R14: the tone's text on its tint, with a dot beside the label.
    const badge = screen.getByTestId('badge');
    expect(badge.className).toContain('tone-success');
    expect(badge).toHaveAttribute('data-tone', 'success');
    expect(badge).toHaveTextContent('Active');
    expect(badge.querySelector('[aria-hidden]')?.className).toContain('rounded-full');
    expect(screen.getByTestId('skeleton')).toHaveAttribute('aria-hidden', 'true');
  });

  it('has empty-state as its default test id', () => {
    render(<EmptyState title="No records yet" description="Add one" />);
    expect(screen.getByTestId('empty-state')).toHaveTextContent('No records yetAdd one');
  });

  it('announces politely or assertively', () => {
    render(
      <>
        <LiveRegion message="3 results" />
        <LiveRegion message="Failed" politeness="assertive" />
      </>,
    );
    expect(screen.getByRole('status')).toHaveTextContent('3 results');
    expect(screen.getByRole('alert')).toHaveTextContent('Failed');
  });
});
