import { tx } from '@/i18n/core';
// The Subnets tab: every network the router hands addresses out on, a box
// each: its VLAN, its addresses, how a device gets on it (its Wi-Fi names,
// and the router's ports drawn as they sit on the back, the ones that lead to
// it filled in), what it may reach, and Edit, which opens its editor. Boxes
// rather than the usual table, as each is a thing of its own to set up and
// the ports read best side by side. Under them, what the marks mean; with no
// subnet of your own yet, a start for the usual ones.
import { GlobeIcon, GlobeXIcon, PlusIcon, TriangleAlertIcon, WifiIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { netmaskOf } from '@/lib/api/network';
import { cn } from '@/lib/utils';
import type { PortInfo } from './bridge';
import { kindIcons } from './kind-icons';
import { PortTile, VlanChip } from './marks';
import { poolLabel, reachable, type SubnetRow } from './subnets';
import { portMarks, type Tint } from './views';
import { type Kind, kinds } from './vnet';

function WifiMark({ ssid }: { ssid: string }): ReactElement {
  return (
    <Badge variant="secondary" className="max-w-full">
      <WifiIcon aria-hidden="true" />
      <span className="sr-only">{tx('menu', 'group.wifi')} </span>
      <span className="truncate">{ssid}</span>
    </Badge>
  );
}

function Fact({ label, mono = false, children }: { label: string; mono?: boolean; children: ReactNode }): ReactElement {
  return (
    <div className="min-w-0">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className={cn('mt-0.5 truncate text-sm font-medium', mono ? 'font-mono' : 'tabular')}>{children}</dd>
    </div>
  );
}

function SubnetBox({
  r,
  ports,
  tint,
  devices,
  onOpen,
}: {
  r: SubnetRow;
  ports: readonly PortInfo[];
  tint: Tint;
  devices: number | undefined;
  onOpen: () => void;
}): ReactElement {
  const marks = portMarks(ports, r);
  // one LuCI has elsewhere opens to be read, not changed
  const fixed = r.target.kind === 'luci';
  const role = r.unsaved ? tx('vlans', 'subnetsTab.notSavedYet') : r.role;
  const Reach = r.internet === false ? GlobeXIcon : GlobeIcon;
  return (
    <li className="relative flex min-w-0 flex-col rounded-xl border bg-card text-card-foreground shadow-xs transition-colors duration-fast hover:border-primary/50">
      <div className="flex flex-col gap-2 border-b px-5 pt-5 pb-4">
        <h3 className="truncate text-base font-semibold">{r.title}</h3>
        <div className="flex min-h-6 min-w-0 items-center gap-2">
          {r.vid !== undefined && <VlanChip vid={r.vid} tint={tint} locked={r.vidLocked} />}
          {role !== undefined && <span className="truncate text-xs text-muted-foreground">{role}</span>}
        </div>
      </div>
      <div className="flex flex-1 flex-col gap-5 px-5 pt-4 pb-5">
        <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
          <Fact label={tx('vlans', 'luciSheet.routerAddress')} mono={r.ipaddr !== undefined}>
            {r.ipaddr ?? tx('vlans', 'subnetsTab.noAddress')}
          </Fact>
          <Fact label={tx('vlans', 'subnetsTab.netmask')} mono={r.prefix !== undefined}>
            {r.prefix === undefined ? '–' : netmaskOf(r.prefix)}
          </Fact>
          <Fact label={tx('vlans', 'luciSheet.handsOut')} mono={r.pool !== undefined}>
            {r.pool === undefined ? tx('vlans', 'subnetsTab.dhcpOff') : poolLabel(r.pool)}
          </Fact>
          <Fact label={tx('vlans', 'subnetsTab.devices2')}>{devices ?? '–'}</Fact>
        </dl>
        <div className="flex flex-col gap-2.5">
          <h4 className="text-xs text-muted-foreground">{tx('vlans', 'mainSheet.howDevicesJoin')}</h4>
          <div className="flex min-h-6 min-w-0 flex-wrap items-center gap-1.5">
            {r.wifi.map((s) => (
              <WifiMark key={s} ssid={s} />
            ))}
            {reachable(r) ? (
              r.wifi.length === 0 && <span className="text-xs text-muted-foreground">{tx('vlans', 'mainSheet.noWiFiOnIt')}</span>
            ) : (
              <span className="inline-flex items-center gap-1.5 text-xs font-medium text-warning">
                <TriangleAlertIcon className="size-3.5" aria-hidden="true" />
                {tx('vlans', 'subnetSheet.nothingLeadsToItYet')}
              </span>
            )}
          </div>
          {marks.length > 0 && (
            <ul className="grid grid-cols-5 gap-2" aria-label={tx('vlans', 'luciSheet.ports')}>
              {marks.map((m) => (
                <li key={m.label} className="min-w-0">
                  <PortTile mark={m} tint={tint} />
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
      <div className="flex items-center justify-between gap-3 border-t py-2 pr-2 pl-5">
        <span className="flex min-w-0 items-start gap-1.5 text-xs text-muted-foreground">
          {r.internet !== undefined && <Reach className="mt-px size-3.5 shrink-0" aria-hidden="true" />}
          {r.reach ?? tx('vlans', 'model.setInLuCI')}
        </span>
        {/* the whole box presses it */}
        <Button
          variant="ghost"
          size="sm"
          className="text-primary after:absolute after:inset-0 after:rounded-xl hover:text-primary"
          aria-label={tx('vlans', fixed ? 'subnetsTab.open2' : 'subnetsTab.edit2', { title: r.title })}
          onClick={onOpen}
        >
          {fixed ? tx('vlans', 'subnetsTab.open') : tx('vlans', 'subnetsTab.edit')}
        </Button>
      </div>
    </li>
  );
}

/** With no subnet of your own yet: the usual ones, a press each, where the first will go. */
function Starts({ onAdd }: { onAdd: (kind: Kind) => void }): ReactElement {
  return (
    <li className="flex min-w-0 flex-col justify-center gap-4 rounded-xl border border-dashed border-rule p-5">
      <p className="text-sm text-muted-foreground">{tx('vlans', 'subnetsTab.keepSomeDevicesApartFromYourOwn')}</p>
      <div className="flex flex-col gap-2">
        {(['devices', 'cameras', 'work'] as const).map((k) => {
          const Icon = kindIcons[k];
          return (
            <Button
              key={k}
              variant="outline"
              className="justify-start"
              onClick={() => {
                onAdd(k);
              }}
            >
              <Icon />
              {kinds[k].title}
            </Button>
          );
        })}
      </div>
    </li>
  );
}

/** What the marks in the boxes mean. */
function JoinLegend(): ReactElement {
  const item = (mark: ReactNode, text: string): ReactElement => (
    <li className="flex items-center gap-2.5">
      {mark}
      <span>{text}</span>
    </li>
  );
  return (
    <section aria-labelledby="join-legend" className="flex flex-col gap-3 text-sm text-muted-foreground">
      <h3 id="join-legend" className="font-medium text-foreground">
        {tx('vlans', 'subnetsTab.howADeviceJoinsASubnet')}
      </h3>
      <ul className="flex flex-col gap-3 sm:flex-row sm:flex-wrap sm:items-center sm:gap-x-8">
        {item(<WifiMark ssid={tx('vlans', 'subnetsTab.ssidItsWiFi')} />, tx('vlans', 'subnetsTab.joinsThatWiFiName'))}
        {item(
          <span className="w-10 shrink-0">
            <PortTile mark={{ label: 'LAN 3', role: 'untagged' }} tint={1} />
          </span>,
          tx('vlans', 'subnetsTab.isPluggedIntoThatPort'),
        )}
        {item(
          <span className="w-10 shrink-0">
            <PortTile mark={{ label: 'LAN 5', role: 'tagged' }} tint={1} />
          </span>,
          tx('vlans', 'subnetsTab.isBehindAVLANSwitchOrAccess'),
        )}
      </ul>
      <p className="max-w-prose">{tx('vlans', 'subnetsTab.aDeviceIsOnTheSubnetIt')}</p>
    </section>
  );
}

export function SubnetsTab({
  rows,
  ports,
  tints,
  devices,
  canAdd,
  showStarts,
  onOpen,
  onAdd,
  children,
}: {
  /** what goes between the boxes and what their marks mean */
  children?: ReactNode;
  rows: readonly SubnetRow[];
  ports: readonly PortInfo[];
  /** each VLAN's colour, by its key */
  tints: Readonly<Record<string, Tint>>;
  /** devices on each now, by row key; undefined until read */
  devices: Readonly<Record<string, number>> | undefined;
  /** a free place for another subnet: eight is the most */
  canAdd: boolean;
  /** no subnet of your own yet: offer the usual ones */
  showStarts: boolean;
  onOpen: (r: SubnetRow) => void;
  onAdd: (kind: Kind) => void;
}): ReactElement {
  return (
    <div className="flex flex-col gap-8">
      <section aria-labelledby="subnets-heading" className="flex flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
          <h2 id="subnets-heading" className="sr-only">
            {tx('vlans', 'subnetsTab.subnets')}
          </h2>
          <p className="max-w-prose text-sm text-muted-foreground">{tx('vlans', 'subnetsTab.eachIsANetworkOfItsOwn')}</p>
          <div className="flex flex-col items-end gap-1">
            <Button
              disabled={!canAdd}
              onClick={() => {
                onAdd('devices');
              }}
            >
              <PlusIcon />
              {tx('vlans', 'subnetSheet.addASubnet')}
            </Button>
            {!canAdd && (
              <span className="text-xs text-muted-foreground">{tx('vlans', 'subnetsTab.eightIsTheMostRemoveOneTo')}</span>
            )}
          </div>
        </div>
        <ul aria-label={tx('vlans', 'subnetsTab.subnets')} className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {rows.map((r) => (
            <SubnetBox
              key={r.key}
              r={r}
              ports={ports}
              tint={r.vkey === undefined ? undefined : tints[r.vkey]}
              devices={devices?.[r.key]}
              onOpen={() => {
                onOpen(r);
              }}
            />
          ))}
          {showStarts && canAdd && <Starts onAdd={onAdd} />}
        </ul>
      </section>
      {children}
      <JoinLegend />
    </div>
  );
}
