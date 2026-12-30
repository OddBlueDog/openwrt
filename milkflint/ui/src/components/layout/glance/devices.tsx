import type { ReactElement } from 'react';
import type { Dashboard } from '@/features/dashboard/use-dashboard';
import { tx, useT } from '@/i18n';
import { formatNumber } from '@/lib/format';
import { deviceGroups } from './model';
import { DeviceEntry, ViewMore } from './pane';

/** Who's online, on each band and on a cable. */
export function Devices({ d, navigate }: { d: Dashboard | undefined; navigate: () => void }): ReactElement {
  const t = useT('shell');
  const groups = d && deviceGroups(d);
  return (
    <>
      <div className="mf-glance-scroll grid content-start gap-3 px-4 pb-1" data-slot="glance-devices">
        {groups === undefined ? (
          <p className="text-sm text-muted-foreground">{t('glance.checking')}</p>
        ) : groups.length === 0 ? (
          <p className="text-sm text-muted-foreground">{tx('dashboard', 'clientsCard.noDevicesAreOnlineRightNow')}</p>
        ) : (
          groups.map(({ id, devices }) => {
            const label = id === 'wired' ? tx('clients', 'connection.wired') : id;
            return (
              <section key={id} aria-label={label}>
                <h3 className="flex items-baseline justify-between gap-2 border-b pb-1 text-xs font-semibold">
                  {label}
                  <span className="font-normal text-muted-foreground tabular">
                    {devices === undefined ? tx('dashboard', 'state.unknown') : formatNumber(devices.length)}
                  </span>
                </h3>
                {devices !== undefined && (
                  <ul>
                    {devices.map((device) => (
                      <DeviceEntry key={device.id} device={device} />
                    ))}
                  </ul>
                )}
              </section>
            );
          })
        )}
      </div>
      <ViewMore to="clients" navigate={navigate} />
    </>
  );
}
