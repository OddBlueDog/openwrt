// The router's LAN ports as a row of toggles, for "which ports lead to this
// subnet": a port pressed is one devices plug into to join it (untagged, its
// primary VLAN). Each says what it's on now, so taking a port from another
// subnet is seen where it's done, and whether something is plugged in. A port
// another bridge has (a subnet set up in LuCI) can't be picked. OpenWrt's
// VLAN membership is underneath.
import { CheckIcon, EthernetPortIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { cn } from '@/lib/utils';
import type { PortLink } from './api';
import type { PortInfo, VlanEntry } from './bridge';
import { isPlugged, withPlugged } from './model';
import { type PortView, portView, roleOf } from './ports';

/** What else a port carries, in the few words its tile has room for: "Main network", "Main network + 1 tagged". */
function carries(view: PortView, name: (key: string) => string): string {
  switch (view.mode) {
    case 'off':
      return 'Not used';
    case 'access':
      return name(view.vlan);
    case 'trunk':
      return view.native === undefined
        ? `${String(view.tagged.length)} tagged`
        : `${name(view.native)} + ${String(view.tagged.length)} tagged`;
    case 'custom':
      return 'Set in LuCI';
  }
}

/** "1 Gbit/s", "Connected", "Unplugged" */
function linkText(link: PortLink | undefined): string {
  if (link?.up !== true) return 'Unplugged';
  if (link.mbit === undefined) return 'Connected';
  return link.mbit >= 1000 ? `${String(link.mbit / 1000)} Gbit/s` : `${String(link.mbit)} Mbit/s`;
}

export function PortPicker({
  label,
  ports,
  vlans,
  vkey,
  name,
  links,
  elsewhere,
  onChange,
}: {
  /** what the group chooses, for screen readers: "Ports for Cameras" */
  label: string;
  ports: readonly PortInfo[];
  vlans: readonly VlanEntry[];
  /** the subnet's VLAN */
  vkey: string;
  /** a VLAN's name, by key */
  name: (key: string) => string;
  links: Readonly<Record<string, PortLink>> | undefined;
  /** ports another bridge has, by port: what has it */
  elsewhere: Readonly<Record<string, string>>;
  onChange: (vlans: VlanEntry[]) => void;
}): ReactElement {
  return (
    <div role="group" aria-label={label}>
      <ul className="grid grid-cols-2 gap-2 min-[25rem]:grid-cols-3 sm:grid-cols-5">
        {ports.map((p) => {
          const on = isPlugged(vlans, vkey, p.device);
          const taken = elsewhere[p.device];
          const rest = portView(
            p.device,
            vlans.filter((v) => v.key !== vkey),
          );
          const link = links?.[p.device];
          const up = link?.up === true;
          // what pressing it changes, said under the port's name
          const now =
            taken !== undefined
              ? `Used by ${taken}`
              : roleOf(vlans, vkey, p.device) === 'tagged'
                ? 'Tagged for it'
                : on
                  ? rest.mode === 'trunk'
                    ? `On it + ${String(rest.tagged.length)} tagged`
                    : 'On it'
                  : carries(rest, name);
          return (
            <li key={p.device} className="min-w-0">
              <button
                type="button"
                aria-pressed={on}
                disabled={taken !== undefined}
                title={taken === undefined ? undefined : `${p.label} is in ${taken}’s own bridge: change it in LuCI`}
                onClick={() => {
                  onChange(withPlugged(vlans, vkey, p.device, !on));
                }}
                className={cn(
                  'flex w-full min-w-0 cursor-pointer flex-col gap-1 rounded-lg border bg-card p-2.5 text-left transition-colors duration-fast hover:border-primary/50',
                  'disabled:cursor-not-allowed disabled:border-dashed disabled:bg-muted disabled:hover:border-border',
                  on && 'border-primary bg-primary/5 ring-1 ring-primary hover:border-primary',
                )}
              >
                <span className="flex w-full items-center gap-1.5">
                  <EthernetPortIcon
                    className={cn('size-4 shrink-0', on ? 'text-primary' : 'text-muted-foreground')}
                    aria-hidden="true"
                  />
                  <span className="min-w-0 flex-1 truncate text-sm font-medium">{p.label}</span>
                  {on && <CheckIcon className="size-4 shrink-0 text-primary" aria-hidden="true" />}
                </span>
                <span className={cn('truncate text-xs', on ? 'text-foreground' : 'text-muted-foreground')} title={now}>
                  {now}
                </span>
                <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
                  <span
                    className={cn('size-1.5 shrink-0 rounded-full', up ? 'bg-success' : 'bg-muted-foreground/40')}
                    aria-hidden="true"
                  />
                  <span className="truncate tabular">{linkText(link)}</span>
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
