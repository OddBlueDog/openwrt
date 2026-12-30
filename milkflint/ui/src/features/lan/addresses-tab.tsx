import { tx } from '@/i18n/core';
import { macVendor, useMacVendors } from '@/lib/mac-vendor';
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
import { MacAddress } from '@/components/mac-address';
import { DataTable } from '@/components/data-table';
import { useLive } from '@/lib/query/use-live';
import { columns4, columns6, relayLine } from './leases';
import { lanQueries } from './queries';

const slaacLine = (): string => tx('lan', 'addressesTab.sLAACAddressesAreTheOnesTheRouter');

function Heading({ title, children }: { title: string; children: string }): ReactElement {
  return (
    <div>
      <h2 className="text-base font-medium">{title}</h2>
      <p className="text-sm text-muted-foreground">{children}</p>
    </div>
  );
}

export function AddressesTab(): ReactElement {
  const vendors = useMacVendors();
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
        network: networkOf(ip, ctx.networks)?.label ?? tx('lan', 'addressesTab.outsideCurrentNetworks'),
      })),
    ) ?? [];
  const matches = (s: string) => s.toLowerCase().includes(search.trim().toLowerCase());
  const { data, error, loading, refresh } = useLive(lanQueries.leases());
  if (data === undefined) {
    return loading ? (
      <p className="text-sm text-muted-foreground">{tx('lan', 'addressesTab.reading')}</p>
    ) : (
      <LoadError error={error} retry={refresh} />
    );
  }
  return (
    <div className="flex flex-col gap-6">
      <ApplyStatus state={state} />
      {clients.isError && <LoadError error={clients.error} retry={() => void clients.refetch()} />}
      {ctx && (
        <section className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <Heading title={tx('lan', 'addressesTab.reservations')}>
              {ctx.lanDhcp === false
                ? tx('lan', 'addressesTab.localDHCPIsOffOnTheMain')
                : tx('lan', 'addressesTab.keepTheSameAddressForADevice')}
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
            aria-label={tx('lan', 'addressesTab.searchReservationsAndLeases')}
            placeholder={tx('lan', 'addressesTab.searchNameIPOrMAC')}
            value={search}
            onChange={(e) => {
              setSearch(e.target.value);
            }}
          />
          {reservations.length > 0 && (
            <DataTable
              label={tx('lan', 'addressesTab.reservations')}
              pageSize={12}
              rows={reservations.filter((r) => matches([r.name, r.ip, r.mac, r.network, macVendor(r.mac, vendors)].join(' ')))}
              rowKey={(r) => r.mac + '/' + r.ip}
              empty={tx('lan', 'empty.NoMatchingReservations')}
              columns={[
                {
                  label: tx('lan', 'addressesTab.name'),
                  cell: (r) => (r.name !== '' ? r.name : tx('lan', 'addressesTab.unnamedDevice')),
                  sort: (r) => r.name,
                },
                {
                  label: tx('lan', 'addressesTab.iPv4Address'),
                  cell: (r) => <span className="font-mono text-xs">{r.ip}</span>,
                  sort: (r) => r.ip,
                },
                { label: 'MAC', cell: (r) => <MacAddress mac={r.mac} />, sort: (r) => r.mac },
                { label: tx('lan', 'addressesTab.network'), cell: (r) => r.network, sort: (r) => r.network },
                {
                  label: tx('lan', 'addressesTab.actions'),
                  hidden: true,
                  cell: (r) => (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={state.phase === 'applying'}
                      aria-label={tx('lan', 'addressesTab.editReservationFor') + r.ip}
                      onClick={() => {
                        setEdit(r.mac);
                      }}
                    >
                      {tx('lan', 'addressesTab.edit')}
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
        <Heading title={tx('lan', 'addressesTab.iPv4Leases')}>
          {tx('lan', 'addressesTab.addressesTheRoutersDHCPServerHasHanded')}
        </Heading>
        <DataTable
          label={tx('lan', 'addressesTab.iPv4Leases')}
          columns={[
            ...columns4,
            {
              label: tx('lan', 'addressesTab.reservation'),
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
                    aria-label={(saved ? tx('lan', 'addressesTab.reservedAt') : tx('lan', 'addressesTab.reserve')) + ip}
                    onClick={() => {
                      if (saved) setEdit(mac);
                      else setAdd({ mac, ip, name: nameError(r.name ?? '') !== undefined ? '' : (r.name ?? '') });
                    }}
                  >
                    {saved ? tx('lan', 'addressesTab.reserved') : tx('lan', 'addressesTab.reserve')}
                  </Button>
                );
              },
            },
          ]}
          rows={data.v4.filter((r) => matches([r.name, r.mac, macVendor(r.mac, vendors), ...r.addrs].join(' ')))}
          rowKey={(r) => r.key}
          empty={
            search.trim() !== ''
              ? tx('lan', 'addressesTab.noMatchingIPv4Leases')
              : ctx?.lanDhcp === false
                ? tx('lan', 'addressesTab.theUpstreamDHCPServerKeepsTheLeases')
                : tx('lan', 'addressesTab.noDeviceHoldsAnIPv4LeaseRight')
          }
        />
      </section>
      <section className="flex flex-col gap-2">
        <Heading title={tx('lan', 'addressesTab.iPv6Addresses')}>
          {tx('lan', 'addressesTab.addressesHandedOutByDHCPv6AndThose')}
        </Heading>
        <DataTable
          label={tx('lan', 'addressesTab.iPv6Addresses')}
          columns={columns6}
          rows={data.v6.filter((r) =>
            matches([r.name, r.mac, macVendor(r.mac, vendors), r.duid, ...r.addrs, ...(r.slaac ?? [])].join(' ')),
          )}
          rowKey={(r) => r.key}
          empty={
            search.trim() !== ''
              ? tx('lan', 'addressesTab.noMatchingIPv6Addresses')
              : tx('lan', 'addressesTab.noDeviceHoldsADHCPv6LeaseOr')
          }
        />
        <p className="text-sm text-muted-foreground">{slaacLine()}</p>
        {data.dhcpv6 === 'relay' && <p className="text-sm text-muted-foreground">{relayLine()}</p>}
        {!ap && data.dhcpv6 === 'off' && (
          <p className="text-sm text-muted-foreground">
            {tx('lan', 'addressesTab.theDHCPv6ServerIsOffSoOnly')}{' '}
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
