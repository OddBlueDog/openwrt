import type { ReactElement } from 'react';
import { displayBand } from '@/features/dashboard/model';
import type { Dashboard } from '@/features/dashboard/use-dashboard';
import { tx, useT } from '@/i18n';
import { formatNumber } from '@/lib/format';
import { bands } from './model';
import { DeviceEntry, ViewMore } from './pane';

/** Each band: its networks, its channel and who's on it. */
export function Wifi({ d, navigate }: { d: Dashboard | undefined; navigate: () => void }): ReactElement {
  const t = useT('shell');
  return (
    <>
      <div className="mf-glance-scroll grid content-start gap-3 px-4 pb-1" data-slot="glance-wifi">
        {d === undefined ? (
          <p className="text-sm text-muted-foreground">{t('glance.checking')}</p>
        ) : d.radios.length === 0 ? (
          <p className="text-sm text-muted-foreground">{tx('dashboard', 'radios.none')}</p>
        ) : (
          bands(d).map(({ id, radio, devices }) => (
            <section key={radio.name} aria-label={displayBand(id)}>
              <h3 className="flex items-baseline justify-between gap-2 border-b pb-1 text-xs font-semibold">
                {displayBand(id)}
                <span className="font-normal text-muted-foreground tabular">
                  {radio.off
                    ? tx('dashboard', 'state.off')
                    : radio.up
                      ? formatNumber(devices.length)
                      : radio.pending === true
                        ? t('glance.checking')
                        : tx('dashboard', 'state.down')}
                </span>
              </h3>
              {!radio.off && (
                <p className="flex justify-between gap-3 pt-1.5 text-xs text-muted-foreground">
                  <span className="min-w-0 wrap-anywhere">
                    {radio.ssids.length > 0 ? radio.ssids.join(', ') : tx('dashboard', 'radios.noNetwork')}
                  </span>
                  {radio.channel !== undefined && (
                    <span className="shrink-0 tabular">
                      {tx('dashboard', 'path.wifi.channel', { channel: String(radio.channel) })}
                    </span>
                  )}
                </p>
              )}
              {devices.length > 0 && (
                <ul>
                  {devices.map((device) => (
                    <DeviceEntry key={device.id} device={device} />
                  ))}
                </ul>
              )}
            </section>
          ))
        )}
      </div>
      <ViewMore to="wifi" navigate={navigate} />
    </>
  );
}
