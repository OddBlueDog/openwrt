// The LAN ports as they are now: each one's link and what it carries (a
// subnet, a trunk, nothing), a port opening its sheet.
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Card, CardContent } from '@/components/ui/card';
import { cn } from '@/lib/utils';
import type { PortLink } from './api';
import type { PortInfo, VlanEntry } from './bridge';
import { portText } from './model';
import { portView } from './ports';

function speed(mbit: number): string {
  return mbit >= 1000 ? `${String(mbit / 1000)} Gbit/s` : `${String(mbit)} Mbit/s`;
}

export function PortsCard({
  ports,
  vlans,
  filtering,
  name,
  links,
  elsewhere,
  onPort,
}: {
  ports: readonly PortInfo[];
  vlans: readonly VlanEntry[];
  /** the bridge filters by VLAN now */
  filtering: boolean;
  name: (key: string) => string;
  links: Readonly<Record<string, PortLink>> | undefined;
  /** ports another bridge has, by port: what has it */
  elsewhere: Readonly<Record<string, string>>;
  onPort: (port: PortInfo) => void;
}): ReactElement {
  return (
    <Card>
      <CardHeading
        title="Ports"
        description="What each Ethernet port carries. Pick one to put it on another network or make it a trunk for a switch or access point."
        status={
          <span className="text-xs text-muted-foreground">
            {filtering ? 'VLAN filtering is on.' : 'One network on every port: no VLAN filtering.'}
          </span>
        }
      />
      <CardContent>
        <ul className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
          {ports.map((p) => {
            const link = links?.[p.device];
            const view = portView(p.device, vlans);
            const up = link?.up === true;
            return (
              <li key={p.device}>
                <button
                  type="button"
                  onClick={() => {
                    onPort(p);
                  }}
                  className="flex w-full cursor-pointer flex-col gap-1.5 rounded-lg border bg-card p-3 text-left transition-colors duration-fast hover:border-primary/50 hover:bg-accent"
                >
                  <span className="flex items-center justify-between gap-2">
                    <span className="text-sm font-medium">{p.label}</span>
                    <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
                      <span className={cn('size-2 rounded-full', up ? 'bg-success' : 'bg-muted-foreground/40')} aria-hidden />
                      {up ? (link.mbit === undefined ? 'Connected' : speed(link.mbit)) : 'Unplugged'}
                    </span>
                  </span>
                  <span className={cn('truncate text-xs', view.mode === 'off' ? 'text-muted-foreground' : 'text-foreground')}>
                    {elsewhere[p.device] === undefined ? portText(view, name) : `Used by ${elsewhere[p.device] ?? ''}`}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      </CardContent>
    </Card>
  );
}
