import { tx } from '@/i18n/core';
import { useMacVendor } from '@/lib/mac-vendor';
import { T } from '@/i18n/react';
// One network the scan heard, in a side sheet: how loud it is here, whether
// it shares this router's channels, and what it says about itself.
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { InfoRow } from '@/components/card-heading';
import { SignalBars } from '@/components/charts/signal-bars';
import { Note } from '@/components/note';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { formatPercent } from '@/lib/format';
import { cn } from '@/lib/utils';
import type { ScannedNetwork } from './api';
import type { Radio } from './model';
import {
  bandLabel,
  channelRange,
  coveredChannels,
  coverLabel,
  overlapMhz,
  securityOf,
  signalWord,
  spanOf,
  standardLabel,
} from './spectrum';

export function NetworkSheet({
  network: n,
  radios,
  onClose,
}: {
  network: ScannedNetwork;
  radios: readonly Radio[];
  onClose: () => void;
}): ReactElement {
  const security = securityOf(n);
  const mine = radios.find((r) => r.band === n.band)?.span;
  const shared = mine === undefined ? 0 : overlapMhz(spanOf(n), mine);
  const exact = mine !== undefined && shared > 0 && spanOf(n)[0] === mine[0] && spanOf(n)[1] === mine[1];
  const manufacturer = n.wps?.manufacturer?.trim() ?? '';
  const vendor = useMacVendor(manufacturer === '' ? n.bssid : undefined);
  const device = [manufacturer === '' ? vendor : manufacturer, n.wps?.model ?? n.wps?.name]
    .filter((x) => x !== undefined)
    .join(' ');
  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent aria-describedby="nearby-network-address">
        <div className="border-b px-6 py-4">
          <SheetTitle className={cn('truncate', n.ssid === null && 'text-muted-foreground italic')}>
            {n.ssid ?? tx('wifi-scan', 'detail.hidden')}
          </SheetTitle>
          <SheetDescription id="nearby-network-address" className="mt-0.5 font-mono text-xs">
            {n.bssid}
          </SheetDescription>
        </div>
        <div className="flex flex-1 flex-col gap-5 overflow-y-auto px-6 py-5">
          <div className="flex items-center gap-3">
            <SignalBars dbm={n.signal ?? undefined} className="h-6 gap-[3px] [&>span]:w-[5px]" />
            <div>
              <div className="text-xl font-semibold tabular">{n.signal === null ? '—' : `${String(n.signal)} dBm`}</div>
              <div className="text-xs text-muted-foreground">
                <T ns="wifi-scan" k="detail.here" values={{ value: signalWord(n.signal) }} />
              </div>
            </div>
          </div>
          {shared > 0 && (
            <Note
              tone="warning"
              icon={<TriangleAlertIcon />}
              title={exact ? tx('wifi-scan', 'detail.exact.title') : tx('wifi-scan', 'detail.overlap.title')}
            >
              {exact
                ? tx('wifi-scan', 'detail.exact.body')
                : tx('wifi-scan', 'detail.itOverlapsMHzOfYourMHzPartly', {
                    shared: String(shared),
                    value: String(mine === undefined ? 0 : mine[1] - mine[0]),
                  })}
            </Note>
          )}
          <div>
            <InfoRow label={tx('wifi-scan', 'detail.band')}>{bandLabel(n.band)}</InfoRow>
            <InfoRow label={tx('wifi-scan', 'detail.channel')}>
              {channelRange(n)} · {n.width} MHz
              {n.width > 20 ? tx('wifi-scan', 'detail.main', { channel: String(n.channel) }) : ''}
            </InfoRow>
            <InfoRow label={tx('wifi-scan', 'detail.covers')}>
              <T
                ns="wifi-scan"
                k="detail.mHz"
                values={{
                  value: coveredChannels(n).length > 1 ? tx('wifi-scan', 'detail.channels') : tx('wifi-scan', 'detail.channel'),
                  value2: coverLabel(n),
                  value3: spanOf(n)[0],
                  value4: spanOf(n)[1],
                }}
              />
            </InfoRow>
            <InfoRow label={tx('wifi-scan', 'detail.standard')}>{standardLabel(n.standard)}</InfoRow>
            <InfoRow label={tx('wifi-scan', 'detail.security')}>
              <span className={security.weak ? 'text-warning' : undefined}>{security.label}</span>
              {n.security.rsn?.mfp === 'required' ? tx('wifi-scan', 'detail.pMF') : ''}
            </InfoRow>
            {n.stations !== undefined && n.stations !== null && (
              <InfoRow label={tx('wifi-scan', 'detail.stations')}>{n.stations}</InfoRow>
            )}
            {n.utilization !== undefined && n.utilization !== null && (
              <InfoRow label={tx('wifi-scan', 'detail.busy')}>{formatPercent(n.utilization)}</InfoRow>
            )}
            {device !== '' && <InfoRow label={tx('wifi-scan', 'detail.device')}>{device}</InfoRow>}
            {n.country !== undefined && n.country !== null && (
              <InfoRow label={tx('wifi-scan', 'detail.country')}>{n.country}</InfoRow>
            )}
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}
