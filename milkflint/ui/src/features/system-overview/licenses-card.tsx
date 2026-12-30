import type { ReactElement } from 'react';
import { DEMO } from '@/components/layout/demo-bar';
import { tx } from '@/i18n/core';

// The router serves them from the package (its features/milkflint/licenses);
// the demo's build puts copies next to the demo (vite.config.ts).
const FILES = DEMO ? `${import.meta.env.BASE_URL}licenses/` : '/licenses/milkflint/';
const link = 'link font-medium underline-offset-4';

/** What MilkFlint's own code is under, and the notices of the libraries it's built with. */
export function LicensesCard(): ReactElement {
  return (
    <section
      aria-labelledby="milkflint-licenses"
      className="flex flex-col gap-2 rounded-xl border bg-card px-5 py-4 text-sm text-muted-foreground shadow-xs"
    >
      <h2 id="milkflint-licenses" className="font-medium text-foreground">
        {tx('system-overview', 'licenses.title')}
      </h2>
      <p className="max-w-4xl">{tx('system-overview', 'licenses.body')}</p>
      <div className="flex flex-wrap gap-x-4 gap-y-1">
        <a href={`${FILES}LICENSE.txt`} target="_blank" rel="noreferrer" className={link}>
          {tx('system-overview', 'licenses.own')}
        </a>
        <a href={`${FILES}THIRD-PARTY-NOTICES.txt`} target="_blank" rel="noreferrer" className={link}>
          {tx('system-overview', 'licenses.thirdParty')}
        </a>
      </div>
    </section>
  );
}
