import { tx } from '@/i18n/core';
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
import { roleLetter } from './ink';
import { isPlugged, withPlugged } from './model';
import { type PortView, portView, roleOf } from './ports';

/** What else a port carries, in the few words its tile has room for: "Main network", "Main network + 1 tagged". */
function carries(view: PortView, name: (key: string) => string): string {
  switch (view.mode) {
    case 'off':
      return tx('vlans', 'model.notUsed');
    case 'access':
      return name(view.vlan);
    case 'trunk':
      return view.native === undefined
        ? tx('vlans', 'model.taggedCount', { count: view.tagged.length })
        : tx('vlans', 'portPicker.tagged', { value: name(view.native), length: String(view.tagged.length) });
    case 'custom':
      return tx('vlans', 'model.setInLuCI');
  }
}

/** "1 Gbit/s", "Connected", "Unplugged" */
function linkText(link: PortLink | undefined): string {
  if (link?.up !== true) return tx('vlans', 'portPicker.unplugged');
  if (link.mbit === undefined) return tx('vlans', 'portPicker.connected');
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
    <div role="group" aria-label={label} className="@container">
      <ul className="grid grid-cols-2 gap-2.5 @lg:grid-cols-3 @3xl:grid-cols-5">
        {ports.map((p) => {
          const on = isPlugged(vlans, vkey, p.device);
          const taken = elsewhere[p.device];
          const rest = portView(
            p.device,
            vlans.filter((v) => v.key !== vkey),
          );
          const link = links?.[p.device];
          const up = link?.up === true;
          const tagged = roleOf(vlans, vkey, p.device) === 'tagged';
          // what pressing it changes, said under the port's name
          const now =
            taken !== undefined
              ? tx('vlans', 'portPicker.usedBy', { taken })
              : tagged
                ? tx('vlans', 'portPicker.taggedForIt')
                : on
                  ? rest.mode === 'trunk'
                    ? tx('vlans', 'portPicker.onItTagged', { length: String(rest.tagged.length) })
                    : tx('vlans', 'portPicker.onIt')
                  : carries(rest, name);
          return (
            <li key={p.device} className="min-w-0">
              <button
                type="button"
                aria-pressed={on}
                disabled={taken !== undefined}
                title={
                  taken === undefined ? undefined : tx('vlans', 'portPicker.isInSOwnBridgeChangeIt', { label: p.label, taken })
                }
                onClick={() => {
                  onChange(withPlugged(vlans, vkey, p.device, !on));
                }}
                className={cn(
                  'flex h-full w-full min-w-0 cursor-pointer flex-col gap-1.5 rounded-lg border bg-card p-3.5 text-left transition-colors duration-fast hover:border-primary/50',
                  'disabled:cursor-not-allowed disabled:border-dashed disabled:bg-muted disabled:hover:border-border',
                  on && 'border-primary bg-primary/5 ring-1 ring-primary hover:border-primary',
                  // drawn as in the boxes and on the map: dashed, with a T
                  tagged && 'border-dashed border-primary hover:border-primary',
                )}
              >
                <span className="flex w-full items-center gap-2">
                  <EthernetPortIcon
                    className={cn('size-5 shrink-0', on || tagged ? 'text-primary' : 'text-muted-foreground')}
                    aria-hidden="true"
                  />
                  <span className="min-w-0 flex-1 truncate text-sm font-medium">{p.label}</span>
                  {on && <CheckIcon className="size-4 shrink-0 text-primary" aria-hidden="true" />}
                  {tagged && (
                    <span className="text-sm font-semibold text-primary" aria-hidden="true">
                      {roleLetter('tagged')}
                    </span>
                  )}
                </span>
                <span className={cn('text-xs text-pretty', on || tagged ? 'text-foreground' : 'text-muted-foreground')}>
                  {now}
                </span>
                <span className="mt-auto flex items-center gap-1.5 text-xs text-muted-foreground">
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
