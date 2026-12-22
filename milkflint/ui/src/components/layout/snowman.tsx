// The logo in December: a snowman standing in the stone, and a little snow
// falling behind him (see sidebar.tsx's Logo, which clips both to the stone
// and lowers the milk to be the snow he stands on). Drawn for 24 to 32 px,
// where a unit of the logo's 64 is half a pixel or less: two balls, eyes and
// buttons, a carrot, a scarf and stick arms (without the arms and buttons, a
// white belly in a dark stone looked like a penguin), and nothing finer.
import type { ReactElement } from 'react';

interface Flake {
  x: number;
  r: number;
  /** Seconds from above the stone's point to under the snow. */
  fall: number;
  /** How far down it is when first drawn, 0 to 1. */
  from: number;
}

// The small ones are further off: slower and fainter. No two keep the same
// time, so the pattern never comes round again while anyone's looking. A few
// show at once (the rest are above the stone, behind him or under the snow),
// and most fall beside him, where there's room to see them.
const FLAKES: readonly Flake[] = [
  { x: 15, r: 1.9, fall: 10.3, from: 0.15 },
  { x: 49, r: 2, fall: 9.4, from: 0.45 },
  { x: 44, r: 1.6, fall: 11.9, from: 0.96 },
  { x: 21, r: 1.5, fall: 12.7, from: 0.42 },
  { x: 53, r: 1.3, fall: 14.9, from: 0.61 },
  { x: 11.5, r: 1.3, fall: 15.8, from: 0.17 },
  { x: 40, r: 1.5, fall: 13.3, from: 0.72 },
  { x: 18, r: 1.4, fall: 14.3, from: 0.96 },
  { x: 47, r: 1.3, fall: 16.7, from: 0.84 },
];

/** A few flakes, each out of sight (above the stone, then under the snow) as its fall starts over. */
export function Snowfall(): ReactElement {
  return (
    <g data-slot="snowfall" className="fill-brand-milk">
      {FLAKES.map((f) => (
        <circle
          key={f.x}
          cx={f.x}
          r={f.r}
          opacity={f.r < 1.6 ? 0.7 : 0.95}
          className="logo-flake"
          style={{ animationDuration: `${String(f.fall)}s`, animationDelay: `${String(-f.fall * f.from)}s` }}
        />
      ))}
    </g>
  );
}

export function Snowman(): ReactElement {
  return (
    <g data-slot="snowman" className="animate-[mf-fade-in_var(--mf-duration-slow)_var(--mf-ease-enter)]">
      <path
        d="M21.5 38 12.5 29.5M42.5 38 51.5 29.5"
        strokeWidth={2.2}
        strokeLinecap="round"
        opacity={0.7}
        className="stroke-brand-milk"
      />
      <g className="fill-brand-milk">
        <circle cx={32} cy={41} r={12} />
        <circle cx={32} cy={22.8} r={9} />
      </g>
      <g className="fill-brand-stone">
        <circle cx={28.6} cy={21.2} r={1.5} />
        <circle cx={35.4} cy={21.2} r={1.5} />
        <circle cx={32} cy={40} r={1.5} />
        <circle cx={32} cy={46} r={1.5} />
      </g>
      <path
        d="M32 23.2 38.2 25.4 32 26.6Z"
        strokeWidth={0.6}
        strokeLinejoin="round"
        className="fill-brand-spark stroke-brand-spark"
      />
      {/* the scarf, and its end hanging */}
      <path
        d="M25 31.2Q32 35 39 31.2M37 33 38.4 39"
        strokeWidth={4}
        strokeLinecap="round"
        fill="none"
        className="stroke-brand-spark"
      />
    </g>
  );
}
