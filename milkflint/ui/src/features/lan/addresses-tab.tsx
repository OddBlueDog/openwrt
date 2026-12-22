// The Addresses tab: who holds an address from the router now, IPv4 from
// DHCP and IPv6 from DHCPv6, with the IPv6 addresses devices picked
// themselves (SLAAC) that the router has seen, refreshed every 30 s.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { type ReactElement, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ApplyStatus } from '@/components/apply-status';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { useApply } from '@/hooks/use-apply';
import { useRouterMode } from '@/lib/router-mode';
import { clientsQueries } from '../clients/queries';
import { DeviceSheet } from '../clients/device-sheet';
import { ReservationActions, ReservationSheet } from '../clients/reservation-actions';
import type { Reservation } from '../clients/import';
import { nameError } from '../clients/model';
import { networkOf } from '../clients/reservations';
import { LoadError } from '@/components/page-states';
import { DataTable } from '@/components/data-table';
import { useLive } from '@/lib/query/use-live';
import { columns4, columns6, RELAY_LINE } from './leases';
import { lanQueries } from './queries';

export const SLAAC_LINE =
  'SLAAC addresses are the ones the router has seen in use lately: a quiet device drops off the list, and phones change their private addresses about once a day, so one device can have several.';

function Heading({ title, children }: { title: string; children: string }): ReactElement {
  return (
    <div>
      <h2 className="text-base font-medium">{title}</h2>
      <p className="text-sm text-muted-foreground">{children}</p>
    </div>
  );
}

export function AddressesTab(): ReactElement {
  const clients = useQuery({ ...clientsQueries.devices(), refetchInterval: 30_000 });
  const ap = useRouterMode() === 'ap';
  const { state, apply } = useApply();
  const [edit, setEdit] = useState<string>();
  const [add, setAdd] = useState<Reservation>();
  const [search, setSearch] = useState('');
  const ctx = clients.data;
  const device = ctx?.devices.find((d) => d.mac === edit);
  const reservations =
    ctx?.devices.flatMap((d) =>
      d.fixed.map((ip) => ({
        mac: d.mac,
        ip,
        name: d.name ?? '',
        network: networkOf(ip, ctx.networks)?.label ?? 'Outside current networks',
      })),
    ) ?? [];
  const matches = (s: string) => s.toLowerCase().includes(search.trim().toLowerCase());
  const { data, error, loading, refresh } = useLive(lanQueries.leases());
  if (data === undefined) {
    return loading ? <p className="text-sm text-muted-foreground">Reading…</p> : <LoadError error={error} retry={refresh} />;
  }
  return (
    <div className="flex flex-col gap-6">
      <ApplyStatus state={state} />
      {clients.isError && <LoadError error={clients.error} retry={() => void clients.refetch()} />}
      {ctx && (
        <section className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <Heading title="Reservations">
              {ctx.lanDhcp === false
                ? 'Local DHCP is off on the main network. Set reservations on the upstream server. Existing entries are kept here.'
                : 'Keep the same address for a device, even after it reconnects.'}
            </Heading>
            <div className="flex flex-wrap gap-2">
              <ReservationActions
                data={ctx}
                full
                disabled={state.phase === 'applying' || (ctx.lanDhcp === false && ctx.networks.length === 1)}
              />
            </div>
          </div>
          <Input
            type="search"
            className="sm:max-w-sm"
            aria-label="Search reservations and leases"
            placeholder="Search name, IP or MAC"
            value={search}
            onChange={(e) => {
              setSearch(e.target.value);
            }}
          />
          {reservations.length > 0 && (
            <DataTable
              label="Reservations"
              pageSize={12}
              rows={reservations.filter((r) => matches([r.name, r.ip, r.mac, r.network].join(' ')))}
              rowKey={(r) => r.mac + '/' + r.ip}
              empty="No matching reservations."
              columns={[
                { label: 'Name', cell: (r) => (r.name !== '' ? r.name : 'Unnamed device'), sort: (r) => r.name },
                { label: 'IPv4 address', cell: (r) => <span className="font-mono text-xs">{r.ip}</span>, sort: (r) => r.ip },
                { label: 'MAC', cell: (r) => <span className="font-mono text-xs">{r.mac}</span>, sort: (r) => r.mac },
                { label: 'Network', cell: (r) => r.network, sort: (r) => r.network },
                {
                  label: 'Actions',
                  hidden: true,
                  cell: (r) => (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={state.phase === 'applying'}
                      aria-label={'Edit reservation for ' + r.ip}
                      onClick={() => {
                        setEdit(r.mac);
                      }}
                    >
                      Edit
                    </Button>
                  ),
                },
              ]}
            />
          )}
          {device && (
            <DeviceSheet
              data={ctx}
              device={device}
              onClose={() => {
                setEdit(undefined);
              }}
              onSave={(changes) =>
                void apply(changes).then((result) => {
                  if (result.phase === 'done') setEdit(undefined);
                })
              }
            />
          )}
          {add && (
            <ReservationSheet
              data={ctx}
              initial={add}
              onClose={() => {
                setAdd(undefined);
              }}
            />
          )}
        </section>
      )}
      <section className="flex flex-col gap-2">
        <Heading title="IPv4 leases">Addresses the router's DHCP server has handed out.</Heading>
        <DataTable
          label="IPv4 leases"
          columns={[
            ...columns4,
            {
              label: 'Reservation',
              cell: (r) => {
                const ip = r.addrs[0],
                  mac = r.mac?.toLowerCase();
                if (!ctx || ip === undefined || mac === undefined) return null;
                const net = networkOf(ip, ctx.networks);
                if (!net || (net.name === 'lan' && ctx.lanDhcp === false)) return '—';
                const saved = reservations.find((x) => x.mac === mac && x.ip === ip);
                return (
                  <Button
                    variant={saved ? 'ghost' : 'outline'}
                    size="sm"
                    disabled={state.phase === 'applying'}
                    aria-label={(saved ? 'Reserved at ' : 'Reserve ') + ip}
                    onClick={() => {
                      if (saved) setEdit(mac);
                      else setAdd({ mac, ip, name: nameError(r.name ?? '') !== undefined ? '' : (r.name ?? '') });
                    }}
                  >
                    {saved ? 'Reserved' : 'Reserve'}
                  </Button>
                );
              },
            },
          ]}
          rows={data.v4.filter((r) => matches([r.name, r.mac, ...r.addrs].join(' ')))}
          rowKey={(r) => r.key}
          empty={
            search.trim() !== ''
              ? 'No matching IPv4 leases.'
              : ctx?.lanDhcp === false
                ? 'The upstream DHCP server keeps the leases on the main network.'
                : 'No device holds an IPv4 lease right now.'
          }
        />
      </section>
      <section className="flex flex-col gap-2">
        <Heading title="IPv6 addresses">
          Addresses handed out by DHCPv6, and those devices picked themselves (SLAAC), as many phones do.
        </Heading>
        <DataTable
          label="IPv6 addresses"
          columns={columns6}
          rows={data.v6.filter((r) => matches([r.name, r.mac, r.duid, ...r.addrs, ...(r.slaac ?? [])].join(' ')))}
          rowKey={(r) => r.key}
          empty={
            search.trim() !== ''
              ? 'No matching IPv6 addresses.'
              : 'No device holds a DHCPv6 lease or has been seen with an IPv6 address right now.'
          }
        />
        <p className="text-sm text-muted-foreground">{SLAAC_LINE}</p>
        {data.dhcpv6 === 'relay' && <p className="text-sm text-muted-foreground">{RELAY_LINE}</p>}
        {!ap && data.dhcpv6 === 'off' && (
          <p className="text-sm text-muted-foreground">
            The DHCPv6 server is off, so only addresses devices picked themselves are listed. It's set on{' '}
            <Link {...pageLink('ipv6')} className="font-medium link">
              IPv6
            </Link>
            .
          </p>
        )}
      </section>
    </div>
  );
}
