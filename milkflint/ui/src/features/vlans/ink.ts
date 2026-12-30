import { tx } from '@/i18n/core';
// How the marks in marks.tsx, the port table and the map are drawn: each
// VLAN's colour as classes on the theme's series colours, and a port's box
// by how it carries the VLAN.
import { cn } from '@/lib/utils';
import type { Role } from './ports';
import type { Tint } from './views';

interface Ink {
  /** the line or swatch */
  fill: string;
  /** a member's border and ground */
  edge: string;
  soft: string;
}

const NONE: Ink = { fill: 'bg-muted-foreground', edge: 'border-muted-foreground', soft: 'bg-muted' };
const INKS: Readonly<Record<NonNullable<Tint>, Ink>> = {
  1: { fill: 'bg-chart-1', edge: 'border-chart-1', soft: 'bg-chart-1/15' },
  2: { fill: 'bg-chart-2', edge: 'border-chart-2', soft: 'bg-chart-2/15' },
  3: { fill: 'bg-chart-3', edge: 'border-chart-3', soft: 'bg-chart-3/15' },
  4: { fill: 'bg-chart-4', edge: 'border-chart-4', soft: 'bg-chart-4/15' },
  5: { fill: 'bg-chart-5', edge: 'border-chart-5', soft: 'bg-chart-5/15' },
  6: { fill: 'bg-chart-6', edge: 'border-chart-6', soft: 'bg-chart-6/15' },
};

export function inkOf(tint: Tint): Ink {
  return tint === undefined ? NONE : INKS[tint];
}

/** How a member's box is drawn: solid for untagged, dashed for tagged, a hairline for a port that isn't on it. */
export function roleClass(role: Role, tint: Tint): string {
  const ink = inkOf(tint);
  if (role === 'untagged') return cn('border-2 text-foreground', ink.edge, ink.soft);
  if (role === 'tagged') return cn('border-2 border-dashed text-foreground', ink.edge);
  return 'border text-muted-foreground';
}

export function roleText(role: Role): string {
  return role === 'untagged'
    ? tx('vlans', 'bridge.untagged')
    : role === 'tagged'
      ? tx('vlans', 'bridge.tagged')
      : tx('vlans', 'bridge.notAMember');
}

/** The letter LuCI and managed switches use: U for untagged, T for tagged. */
export function roleLetter(role: Exclude<Role, 'off'>): string {
  return role === 'tagged' ? 'T' : 'U';
}
