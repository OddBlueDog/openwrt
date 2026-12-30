import { tx } from '@/i18n/core';
// Each processor core's use now as a small ring, its share drawn round it
// and the figure inside: the CPU tile and the CPU widget one row tall, where
// a bar per core won't fit. A busy core is drawn in the warning colour and
// says so in its name, not by colour alone. The figure is drawn in the
// ring's own units (the SVG's), not the theme's text size, so it stays
// inside the ring whatever the theme, the font and the figure.
import type { ReactElement } from 'react';
import { formatPercent } from '@/lib/format';
import { cn } from '@/lib/utils';
import { coreColor } from './cpu';
import { CORE_BUSY } from './model';

// In the ring's 36 units: a thin ring, so the figure has 28 across inside it.
const STROKE = 3;
const RADIUS = 18 - STROKE / 2 - 1;
/** The figure's text size: up to two digits and the "%"; all three digits. */
const FIGURE = 11;
const FIGURE_FULL = 10;
/** "100%" across, at most: inside the ring at the height its digits reach. */
const FIGURE_FULL_WIDTH = 24;

export function CoreRings({
  cores,
  onHighlight,
  className,
}: {
  cores: readonly (number | null)[];
  onHighlight?: (core: number | undefined) => void;
  className?: string;
}): ReactElement {
  return (
    <ul aria-label={tx('dashboard', 'cores.label')} className={cn('flex flex-wrap gap-1 @sm:gap-2', className)}>
      {cores.map((c, i) => {
        const share = Math.round(Math.max(0, Math.min(1, c ?? 0)) * 100);
        const busy = c !== null && c >= CORE_BUSY;
        const name = tx('dashboard', 'coreRings.core', {
          value: String(i + 1),
          value2: c === null ? tx('dashboard', 'coreRings.noReading') : formatPercent(c),
          value3: busy ? tx('dashboard', 'coreRings.busy') : '',
        });
        return (
          <li
            key={i}
            className="size-9 shrink-0"
            title={name}
            onPointerEnter={() => onHighlight?.(i)}
            onPointerLeave={() => onHighlight?.(undefined)}
          >
            <svg viewBox="0 0 36 36" className="size-full" aria-hidden="true">
              <circle cx="18" cy="18" r={RADIUS} fill="none" strokeWidth={STROKE} className="stroke-muted" />
              {share > 0 && (
                <circle
                  cx="18"
                  cy="18"
                  r={RADIUS}
                  fill="none"
                  strokeWidth={STROKE}
                  strokeLinecap="round"
                  pathLength={100}
                  strokeDasharray={`${String(share)} 100`}
                  // from the top, clockwise
                  transform="rotate(-90 18 18)"
                  stroke={busy ? 'var(--warning)' : coreColor(i)}
                  className="transition-[stroke-dasharray] duration-base"
                />
              )}
              {/* "100%" is held to the width the ring has inside; the shorter figures have room */}
              <text
                x="18"
                y="18"
                textAnchor="middle"
                dominantBaseline="central"
                fontSize={share >= 100 ? FIGURE_FULL : FIGURE}
                {...(share >= 100 ? { textLength: FIGURE_FULL_WIDTH, lengthAdjust: 'spacingAndGlyphs' } : {})}
                className={cn('font-medium tabular', busy ? 'fill-warning' : 'fill-foreground')}
              >
                {c === null ? '—' : `${String(share)}%`}
              </text>
            </svg>
            <span className="sr-only">{name}</span>
          </li>
        );
      })}
    </ul>
  );
}
