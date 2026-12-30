import { tx } from '@/i18n/core';
import { FlaskConicalIcon } from 'lucide-react';
import type { ReactElement } from 'react';

/** The demo build's own mode: a pretend router in the browser (src/demo). */
export const DEMO = import.meta.env.MODE === 'demo';

/**
 * Above every page of the demo: what it is, and that nothing it changes
 * lasts. Reloading starts over.
 */
export function DemoBar(): ReactElement {
  return (
    <div className="mb-6 flex items-center gap-3 rounded-lg border border-info/30 bg-info-subtle px-3 py-2 text-sm">
      <FlaskConicalIcon aria-hidden="true" className="size-4 shrink-0 text-info" />
      <p className="min-w-0 flex-1">
        <span className="font-semibold">{tx('shell', 'demoBar.demoWithMadeUpData')}</span>
        <span className="hidden sm:inline"> {tx('shell', 'demoBar.lookAroundAndChangeAnythingSavesStay')}</span>
      </p>
      <button
        type="button"
        onClick={() => {
          location.reload();
        }}
        className="shrink-0 cursor-pointer font-semibold text-foreground underline underline-offset-2 hover:no-underline"
      >
        {tx('shell', 'demoBar.startOver')}
      </button>
    </div>
  );
}
