import { tx } from '@/i18n/core';
// The map: the whole network as a logical (layer 3) diagram, the way network
// diagrams usually draw one. The internet, the router under it, and from the
// router a line per subnet, labelled with its VLAN ID and address range, that
// starts at the router's address on it (its devices' gateway). What hangs
// from a line is how devices join: Wi-Fi names, ports, and how many are on it
// now. A VLAN the router isn't on starts clear of it. A trunk port hangs from
// every line it carries: pointing at one lights it up on them all.
import { CastIcon, EthernetPortIcon, GlobeIcon, GlobeXIcon, MonitorSmartphoneIcon, RouterIcon, WifiIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Card, CardContent } from '@/components/ui/card';
import { cn } from '@/lib/utils';
import type { PortInfo } from './bridge';
import { inkOf, roleClass, roleLetter, roleText } from './ink';
import { VlanChip } from './marks';
import { PortLegend } from './port-table';
import type { SubnetTarget } from './subnets';
import type { MapLine, Tint } from './views';

/** The router's column: the lines start at its right edge. */
const RAIL = 'w-28 sm:w-40';
const COLUMNS = 'grid grid-cols-[7rem_minmax(0,1fr)] sm:grid-cols-[10rem_minmax(0,1fr)]';

/** Something on a line, on a stem from it. On a phone they wrap, so one line down the side joins them instead. */
function Hung({ tint, children }: { tint: Tint; children: ReactNode }): ReactElement {
  return (
    <li className="flex min-w-0 flex-col items-center">
      <span className={cn('hidden h-3 w-0.5 sm:block', inkOf(tint).fill)} aria-hidden="true" />
      {children}
    </li>
  );
}

const NODE = 'flex h-8 max-w-full min-w-0 items-center gap-1.5 rounded-lg px-2.5 text-xs font-medium whitespace-nowrap';

function Line({
  line,
  devices,
  ports,
  hot,
  onHot,
  onOpen,
  onPort,
}: {
  line: MapLine;
  devices: number | undefined;
  ports: readonly PortInfo[];
  /** the port pointed at, by its label */
  hot: string | undefined;
  onHot: (label: string | undefined) => void;
  onOpen: () => void;
  onPort: (port: PortInfo) => void;
}): ReactElement {
  const ink = inkOf(line.tint);
  const routed = line.gateway !== undefined;
  const Reach = line.internet === false ? GlobeXIcon : GlobeIcon;
  return (
    <li className={cn(COLUMNS, 'relative')}>
      <div className="col-start-2 flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1 pb-1.5 pl-4">
        <button type="button" onClick={onOpen} className="min-w-0 cursor-pointer truncate text-sm font-semibold hover:underline">
          {line.title}
        </button>
        {line.vid !== undefined && <VlanChip vid={line.vid} tint={line.tint} />}
        {line.network !== undefined && <span className="font-mono text-xs text-muted-foreground">{line.network}</span>}
        <span className="flex items-center gap-1.5 text-xs text-muted-foreground lg:ml-auto">
          {line.reach !== undefined && <Reach className="size-3.5 shrink-0" aria-hidden="true" />}
          {line.reach ?? (routed ? tx('vlans', 'model.setInLuCI') : tx('vlans', 'vlansTab.passesBetweenPorts'))}
        </span>
      </div>
      <div className="col-start-1 flex h-4 min-w-0 items-center justify-end pr-3">
        {routed && (
          <span className="truncate font-mono text-xs">
            <span className="sr-only">{tx('vlans', 'luciSheet.routerAddress')} </span>
            {line.gateway}
          </span>
        )}
      </div>
      <div className={cn('relative flex h-4 items-center', !routed && 'pl-4')}>
        <span className={cn('h-1 w-full', ink.fill, routed ? 'rounded-r-full' : 'rounded-full')} aria-hidden="true" />
        {routed && (
          <span className={cn('absolute -left-1.5 size-3 rounded-full ring-2 ring-card', ink.fill)} aria-hidden="true" />
        )}
      </div>
      <ul className="relative col-start-2 flex min-w-0 flex-wrap gap-2 pt-1 pl-6 sm:-mt-1.5 sm:gap-x-3 sm:gap-y-0 sm:pt-0 sm:pl-4">
        <li className={cn('absolute -top-2 bottom-0 left-4 w-0.5 rounded-b-full sm:hidden', ink.fill)} aria-hidden="true" />
        {line.wifi.map((s) => (
          <Hung key={s} tint={line.tint}>
            <span className={cn(NODE, 'border bg-card')}>
              <WifiIcon className="size-3.5 shrink-0" aria-hidden="true" />
              <span className="sr-only">{tx('menu', 'group.wifi')}</span>
              <span className="truncate">{s}</span>
            </span>
          </Hung>
        ))}
        {line.ports.map((m) => {
          const port = ports.find((p) => p.label === m.label);
          const inside = (
            <>
              <EthernetPortIcon className="size-3.5 shrink-0" aria-hidden="true" />
              {m.label}
              {m.role === 'tagged' && (
                <span className="font-semibold" aria-hidden="true">
                  {roleLetter(m.role)}
                </span>
              )}
              <span className="sr-only"> {roleText(m.role)}</span>
            </>
          );
          const look = cn(NODE, roleClass(m.role, line.tint));
          return (
            <Hung key={m.label} tint={line.tint}>
              {port === undefined ? (
                <span className={look}>{inside}</span>
              ) : (
                <button
                  type="button"
                  className={cn(look, 'cursor-pointer transition-shadow duration-fast', hot === m.label && 'ring-2 ring-ring')}
                  onClick={() => {
                    onPort(port);
                  }}
                  onMouseEnter={() => {
                    onHot(m.label);
                  }}
                  onMouseLeave={() => {
                    onHot(undefined);
                  }}
                  onFocus={() => {
                    onHot(m.label);
                  }}
                  onBlur={() => {
                    onHot(undefined);
                  }}
                >
                  {inside}
                </button>
              )}
            </Hung>
          );
        })}
        {devices !== undefined && devices > 0 && (
          <Hung tint={line.tint}>
            <span className={cn(NODE, 'bg-muted tabular')}>
              <MonitorSmartphoneIcon className="size-3.5 shrink-0" aria-hidden="true" />
              {tx('vlans', 'map.deviceCount', { count: devices })}
            </span>
          </Hung>
        )}
        {line.discovery && (
          <Hung tint={line.tint}>
            <span className={cn(NODE, 'border border-dashed bg-card')}>
              <CastIcon className="size-3.5 shrink-0" aria-hidden="true" />
              {tx('vlans', 'discovery.foundFromTheMainNetwork')}
            </span>
          </Hung>
        )}
        {line.wifi.length + line.ports.length === 0 && (
          <li className="text-xs text-warning sm:pt-3">{tx('vlans', 'subnetSheet.nothingLeadsToItYet')}</li>
        )}
      </ul>
    </li>
  );
}

export function MapTab({
  lines,
  ports,
  devices,
  onOpen,
  onPort,
}: {
  lines: readonly MapLine[];
  ports: readonly PortInfo[];
  /** devices on each subnet now, by its key; undefined until read */
  devices: Readonly<Record<string, number>> | undefined;
  onOpen: (target: SubnetTarget) => void;
  onPort: (port: PortInfo) => void;
}): ReactElement {
  const [hot, setHot] = useState<string>();
  return (
    <Card>
      <CardHeading title={tx('vlans', 'map.networkMap')} description={tx('vlans', 'map.description')} />
      <CardContent className="flex flex-col gap-6">
        <div>
          <div className={cn(RAIL, 'flex flex-col items-center')}>
            <span className={cn(NODE, 'w-full justify-center border bg-card')}>
              <GlobeIcon className="size-4 shrink-0" aria-hidden="true" />
              {tx('vlans', 'subnetSheet.internet')}
            </span>
            <span className="h-5 w-0.5 bg-rule" aria-hidden="true" />
          </div>
          <div className="relative pb-5">
            <div className={cn(RAIL, 'absolute inset-y-0 left-0 rounded-xl border bg-muted/60')} aria-hidden="true" />
            <div className={cn(RAIL, 'relative flex items-center justify-center gap-2 px-3 py-3 text-sm font-semibold')}>
              <RouterIcon className="size-4 shrink-0" aria-hidden="true" />
              {tx('vlans', 'map.router')}
            </div>
            <ul className="flex flex-col gap-6" aria-label={tx('vlans', 'subnetsTab.subnets')}>
              {lines.map((line) => (
                <Line
                  key={line.key}
                  line={line}
                  devices={devices?.[line.key]}
                  ports={ports}
                  hot={hot}
                  onHot={setHot}
                  onOpen={() => {
                    onOpen(line.target);
                  }}
                  onPort={onPort}
                />
              ))}
            </ul>
          </div>
        </div>
        <div className="border-t pt-4 text-xs text-muted-foreground">
          <PortLegend />
        </div>
      </CardContent>
    </Card>
  );
}
