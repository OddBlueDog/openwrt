import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// A local revision can include changes beyond the OpenWrt commit in
// the package URL. Older builds link to the upstream history instead.
import type { ReactElement } from 'react';
import { packageSource } from '@/lib/package-versions';
import type { BanipStatus } from './api';

const link = 'link font-medium underline-offset-4';
const GPL3 = 'https://www.gnu.org/licenses/gpl-3.0.txt';
export const BANIP_HISTORY = 'https://github.com/openwrt/packages/commits/openwrt-25.12/net/banip';

export function LicenseCard({ s }: { s: BanipStatus }): ReactElement {
  const version = s.version ?? '';
  const source = packageSource('banip', version);
  return (
    <section
      aria-labelledby="banip-license"
      className="flex flex-col gap-2 rounded-xl border bg-card px-5 py-4 text-sm text-muted-foreground shadow-xs"
    >
      <h2 id="banip-license" className="font-medium text-foreground">
        {tx('banip', 'license.title')}
      </h2>
      <p className="max-w-4xl">{tx('banip', 'licenseCard.banIPByDirkBrenkenIsFreeSoftware')}</p>
      <p className="max-w-4xl">{tx('banip', 'licenseCard.banIPComesFromMilkFlintsOwnPackageFeed')}</p>
      <div className="flex flex-wrap gap-x-4 gap-y-1">
        <a href={s.licenses?.banip ?? GPL3} target="_blank" rel="noreferrer" className={link}>
          {tx('banip', 'license.gpl')}
        </a>
        {s.licenses?.gawk !== null && s.licenses?.gawk !== undefined && (
          <a href={s.licenses.gawk} target="_blank" rel="noreferrer" className={link}>
            {tx('banip', 'license.gawk')}
          </a>
        )}
        {source !== undefined && (
          <a href={source} target="_blank" rel="noreferrer" className={link}>
            <T ns="banip" k="licenseCard.sourceCode" values={{ value: tx('banip', 'licenseCard.banIP', { version }) }} />
          </a>
        )}
        <a href={s.source ?? BANIP_HISTORY} target="_blank" rel="noreferrer" className={link}>
          OpenWrt
        </a>
        <a href="https://www.gnu.org/software/gawk/" target="_blank" rel="noreferrer" className={link}>
          {tx('banip', 'licenseCard.gNUAwk')}
        </a>
      </div>
    </section>
  );
}
