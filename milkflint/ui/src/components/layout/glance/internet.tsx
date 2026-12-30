import type { ReactElement } from 'react';
import { mainRouter } from '@/features/dashboard/glance';
import type { Dashboard } from '@/features/dashboard/use-dashboard';
import { wanBehindNat } from '@/features/firewall/api';
import { tx, useT } from '@/i18n';
import { ipv4, wanIpv6 } from '@/lib/api/network';
import { formatDurationShort } from '@/lib/format';
import { label } from '@/features/multi-wan/model';
import type { Line } from './model';
import { Fact, ViewMore } from './pane';

const bare = (address: string | undefined): string | undefined => address?.split('/')[0];

/** The router's way out: its addresses, each copied with a click. In access point mode, the way to the main router. */
export function Internet({ d, ap, navigate }: { d: Dashboard | undefined; ap: boolean; navigate: () => void }): ReactElement {
  const t = useT('shell');
  // up over IPv6 alone is up
  const lines = ap ? [d?.lan] : [d?.wan, d?.wan6];
  const line = lines.find((l) => l?.up === true) ?? lines.find((l) => l !== undefined);
  const address = bare(ipv4(d?.wan));
  const v6 = wanIpv6([d?.wan6, d?.wan]);
  const lan = bare(ipv4(d?.lan));
  const dns = [...new Set(lines.flatMap((l) => l?.['dns-server'] ?? []))];
  const facts: [label: string, value: string | undefined][] = ap
    ? [[tx('dashboard', 'glance.mainRouter'), mainRouter(d?.lan)]]
    : [
        [tx('dashboard', wanBehindNat(address) === undefined ? 'details.publicAddress' : 'details.wanAddress'), address],
        ['IPv6', bare(v6.address)],
        [tx('dashboard', 'details.ipv6Range'), v6.range],
        [tx('dashboard', 'details.gateway'), mainRouter(d?.wan) ?? mainRouter(d?.wan6)],
      ];
  facts.push([tx('dashboard', 'details.thisRouter'), lan]);
  for (const server of dns) facts.push(['DNS', server]);
  return (
    <>
      <div className="mf-glance-scroll px-4 pb-1" data-slot="glance-internet">
        {d === undefined ? (
          <p className="text-sm text-muted-foreground">{t('glance.checking')}</p>
        ) : (
          <dl className="grid content-start">
            {line?.up !== true && (
              <Fact
                label={tx('dashboard', 'details.connection')}
                value={tx('dashboard', line === undefined ? 'state.notSetUp' : 'state.offline')}
                copy={false}
              />
            )}
            {facts.map(([label, value]) =>
              value === undefined ? null : <Fact key={label + value} label={label} value={value} />,
            )}
            {line?.up === true && line.uptime !== undefined && (
              <Fact label={tx('dashboard', 'details.connectedFor')} value={formatDurationShort(line.uptime)} copy={false} />
            )}
          </dl>
        )}
      </div>
      <ViewMore to={ap ? 'mode' : 'internet'} navigate={navigate} />
    </>
  );
}

/** Multi-WAN's connections, the first in line first. */
export function Lines({ lines, navigate }: { lines: Line[]; navigate: () => void }): ReactElement {
  return (
    <>
      <div className="mf-glance-scroll grid content-start gap-3 px-4 pb-1" data-slot="glance-lines">
        {lines.map((line) => {
          const { name, usable, health, address, gateway } = line;
          const state = !usable ? 'state.offline' : health === 'unknown' ? 'state.unknown' : 'state.online';
          return (
            <section key={name} aria-label={label(line)}>
              <h3 className="flex items-baseline justify-between gap-2 border-b pb-1 text-xs font-semibold">
                {label(line)}
                <span className={usable ? 'font-normal text-muted-foreground' : 'font-medium text-warning'}>
                  {tx('dashboard', state)}
                </span>
              </h3>
              <dl className="pt-1">
                {address !== undefined && <Fact label="IP" value={address} />}
                {gateway !== undefined && <Fact label={tx('dashboard', 'details.gateway')} value={gateway} />}
              </dl>
            </section>
          );
        })}
      </div>
      <ViewMore to="multi-wan" navigate={navigate} />
    </>
  );
}
