// The languages' flags, drawn here (no emoji: Windows has no flag emoji, and
// none at all for Wales or Scotland). Each is drawn in its own proportions
// and shown in a 4:3 box, cropped to the middle as flag sets do. A flag says
// which language is set, never on its own: the language's name is always
// beside it, so flags are hidden from screen readers.
import { type ReactElement, type ReactNode, useId } from 'react';
import { cn } from '@/lib/utils';
import type { FlagId } from './flag-ids';

type Draw = (id: string) => { viewBox: string; body: ReactNode };

const horizontal = (colors: readonly string[]): ReturnType<Draw> => ({
  viewBox: `0 0 3 ${String(colors.length)}`,
  body: colors.map((c, i) => <rect key={c} y={i} width="3" height="1" fill={c} />),
});
const vertical = (colors: readonly string[]): ReturnType<Draw> => ({
  viewBox: `0 0 ${String(colors.length)} 2`,
  body: colors.map((c, i) => <rect key={c} x={i} width="1" height="2" fill={c} />),
});

/** A five-pointed star's outline: centre, outer radius, the angle its first point aims at (degrees, 0 = right). */
function star(cx: number, cy: number, r: number, aim: number): string {
  const inner = r * 0.381966;
  const points: string[] = [];
  for (let i = 0; i < 10; i++) {
    const a = ((aim + i * 36) * Math.PI) / 180;
    const rr = i % 2 === 0 ? r : inner;
    points.push(`${(cx + rr * Math.cos(a)).toFixed(3)},${(cy + rr * Math.sin(a)).toFixed(3)}`);
  }
  return points.join(' ');
}

const aimAt = (x: number, y: number, tx: number, ty: number): number => (Math.atan2(ty - y, tx - x) * 180) / Math.PI;

const draw: Readonly<Record<FlagId, Draw>> = {
  // the Union Flag, with its counterchanged red saltire
  gb: (id) => ({
    viewBox: '0 0 60 30',
    body: (
      <>
        <clipPath id={`${id}-t`}>
          <path d="M30,15h30v15zv15h-30zh-30v-15zv-15h30z" />
        </clipPath>
        <rect width="60" height="30" fill="#012169" />
        <path d="M0,0L60,30M60,0L0,30" stroke="#fff" strokeWidth="6" />
        <path d="M0,0L60,30M60,0L0,30" clipPath={`url(#${id}-t)`} stroke="#C8102E" strokeWidth="4" />
        <path d="M30,0v30M0,15h60" stroke="#fff" strokeWidth="10" />
        <path d="M30,0v30M0,15h60" stroke="#C8102E" strokeWidth="6" />
      </>
    ),
  }),
  // the civil flag, without the arms: red, yellow twice as wide, red
  es: () => ({
    viewBox: '0 0 750 500',
    body: (
      <>
        <rect width="750" height="500" fill="#AA151B" />
        <rect y="125" width="750" height="250" fill="#F1BF00" />
      </>
    ),
  }),
  // the crescent and star, by the flag law's proportions (G = the flag's height)
  tr: () => ({
    viewBox: '0 -30000 90000 60000',
    body: (
      <>
        <rect y="-30000" width="90000" height="60000" fill="#E30A17" />
        <path
          fill="#fff"
          d="m41750 0 13568-4408-8386 11541V-7133l8386 11541zm925 8021a15000 15000 0 1 1 0-16042 12000 12000 0 1 0 0 16042z"
        />
      </>
    ),
  }),
  fr: () => vertical(['#002395', '#fff', '#ED2939']),
  de: () => horizontal(['#000', '#DD0000', '#FFCE00']),
  // a large star and four small ones, each pointing at its centre
  cn: () => ({
    viewBox: '0 0 30 20',
    body: (
      <>
        <rect width="30" height="20" fill="#EE1C25" />
        <polygon fill="#FFFF00" points={star(5, 5, 3, -90)} />
        {(
          [
            [10, 2],
            [12, 4],
            [12, 7],
            [10, 9],
          ] as const
        ).map(([x, y]) => (
          <polygon key={`${String(x)}-${String(y)}`} fill="#FFFF00" points={star(x, y, 1, aimAt(x, y, 5, 5))} />
        ))}
      </>
    ),
  }),
  tw: () => ({
    viewBox: '0 0 36 24',
    body: (
      <>
        <rect width="36" height="24" fill="#FE0000" />
        <rect width="18" height="12" fill="#000095" />
        <g transform="translate(9 6)" fill="#fff">
          {Array.from({ length: 12 }, (_, i) => (
            <path key={i} transform={`rotate(${String(i * 30)})`} d="M0-4.5 0.65-2H-0.65Z" />
          ))}
          <circle r="2.4" stroke="#000095" strokeWidth="0.3" />
        </g>
      </>
    ),
  }),
  jp: () => ({
    viewBox: '0 0 900 600',
    body: (
      <>
        <rect width="900" height="600" fill="#fff" />
        <circle cx="450" cy="300" r="180" fill="#BC002D" />
      </>
    ),
  }),
  it: () => vertical(['#009246', '#fff', '#CE2B37']),
  // the taegeuk and the four trigrams on the flag's diagonals
  kr: () => ({
    viewBox: '-36 -24 72 48',
    body: (
      <>
        <rect x="-36" y="-24" width="72" height="48" fill="#fff" />
        <g transform="rotate(-56.3099325)">
          <path d="M-6-25H6M-6-22H6M-6-19H6M-6 19H6M-6 22H6M-6 25H6" stroke="#000" strokeWidth="2" />
          <path d="M0,17v10" stroke="#fff" />
          <circle r="12" fill="#CD2E3A" />
          <path d="M0-12A6,6 0 0,0 0,0A6,6 0 0,1 0,12A12,12 0 0,1 0-12z" fill="#0047A0" />
        </g>
        <g transform="rotate(-123.690068)">
          <path d="M-6-25H6M-6-22H6M-6-19H6M-6 19H6M-6 22H6M-6 25H6" stroke="#000" strokeWidth="2" />
          <path d="M0-23.5v3M0,17v3.5M0,23.5v3" stroke="#fff" />
        </g>
      </>
    ),
  }),
  ru: () => horizontal(['#fff', '#0039A6', '#D52B1E']),
  // green, the yellow rhombus, the blue globe with its white band (without the stars and motto)
  br: (id) => ({
    viewBox: '0 0 20 14',
    body: (
      <>
        <clipPath id={`${id}-globe`}>
          <circle cx="10" cy="7" r="3.5" />
        </clipPath>
        <rect width="20" height="14" fill="#009C3B" />
        <polygon points="1.7,7 10,1.7 18.3,7 10,12.3" fill="#FFDF00" />
        <circle cx="10" cy="7" r="3.5" fill="#002776" />
        <path d="M6.2,7.9A9,9 0 0 1 13.9,7.3" fill="none" stroke="#fff" strokeWidth="0.55" clipPath={`url(#${id}-globe)`} />
      </>
    ),
  }),
  // white over green, the red dragon passant facing the hoist
  wales: () => ({
    viewBox: '0 0 1000 600',
    body: (
      <>
        <rect width="1000" height="300" fill="#fff" />
        <rect y="300" width="1000" height="300" fill="#00AB39" />
        <g fill="#D30731">
          {/* wings */}
          <path d="M430,300C418,226 398,164 362,96C414,118 446,140 468,172C478,124 500,94 532,66C548,118 548,160 542,192C572,152 604,128 648,116C626,192 604,246 566,304Z" />
          {/* tail, curling up behind and ending in a spade */}
          <path d="M688,318C762,298 802,258 800,198C800,168 818,148 838,138L826,104L884,118L862,162L848,152C836,172 832,192 832,212C834,292 784,344 704,364Z" />
          {/* body */}
          <path d="M330,298C400,276 560,276 692,298C770,312 774,402 702,424C580,446 420,446 348,424C296,408 288,320 330,298Z" />
          {/* neck and head, jaws open */}
          <path d="M404,312C360,292 318,262 296,226L262,196L232,212L156,198L214,178L148,160L212,140L238,112L250,148L282,160C316,186 344,236 430,292Z" />
          {/* forelegs: one raised, one on the ground */}
          <path d="M366,362C326,376 292,388 262,378L226,394L248,366L222,354L262,350C302,352 330,340 352,326Z" />
          <path d="M392,404L382,482L354,504L404,504L414,482L434,410Z" />
          {/* hind legs */}
          <path d="M610,412L600,482L572,504L622,504L632,482L652,416Z" />
          <path d="M688,400C722,420 734,452 722,482L700,504L748,504L754,472C764,440 752,408 720,388Z" />
        </g>
      </>
    ),
  }),
  // the Saltire: a white saltire on blue
  scotland: () => ({
    viewBox: '0 0 5 3',
    body: (
      <>
        <rect width="5" height="3" fill="#005EB8" />
        <path d="M0,0L5,3M5,0L0,3" stroke="#fff" strokeWidth="0.6" />
      </>
    ),
  }),
};

/**
 * A language's flag in a 4:3 box (sized by className; 1.25em wide by
 * default), with a hairline edge so white flags show on a white page.
 */
export function Flag({ flag, className }: { flag: FlagId; className?: string }): ReactElement {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, '');
  const { viewBox, body } = draw[flag](`flag-${id}`);
  return (
    <span
      aria-hidden="true"
      className={cn(
        'relative inline-block aspect-[4/3] w-[1.25em] shrink-0 overflow-hidden rounded-[0.15em] align-[-0.15em] after:absolute after:inset-0 after:rounded-[inherit] after:shadow-[inset_0_0_0_1px_rgb(0_0_0/0.18)]',
        className,
      )}
    >
      <svg viewBox={viewBox} preserveAspectRatio="xMidYMid slice" className="block size-full">
        {body}
      </svg>
    </span>
  );
}
