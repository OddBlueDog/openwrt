import { type ReactElement, useId } from 'react';
import { MILK, STONE, STONE_RIM } from '@/lib/logo';

/** The logo, with its milk apart so that it can move (style.css). */
export function Mark({ className }: { className: string }): ReactElement {
  const clip = useId();
  return (
    <svg className={className} viewBox="0 0 64 64" aria-hidden="true">
      <clipPath id={clip}>
        <path d={STONE} />
      </clipPath>
      <path d={STONE} strokeWidth={STONE_RIM} strokeLinejoin="round" className="fill-brand-stone stroke-brand-stone" />
      <g clipPath={`url(#${clip})`} className="fill-brand-milk">
        <path className="mf-glance-wave" d={MILK} />
      </g>
    </svg>
  );
}
