import { tx } from '@/i18n/core';
// The ports one network is on: a row per port with how it carries it (not
// at all, untagged for a device plugged in there, tagged for a switch or
// access point), and what else the port carries, so a change that takes a
// port from another network says so where it's made.
import type { ReactElement } from 'react';
import { Segmented } from '@/components/ui/segmented';
import type { PortInfo, VlanEntry } from './bridge';
import { portText } from './model';
import { type Role, portView, roleOf, withRole } from './ports';
import type { PortLink } from './api';

const ROLES = [
  {
    value: 'off',
    get label(): string {
      return tx('vlans', 'portRoles.notOnIt');
    },
  },
  {
    value: 'untagged',
    get label(): string {
      return tx('vlans', 'bridge.untagged');
    },
    get title(): string {
      return tx('vlans', 'portRoles.aDevicePluggedInHereIsOn');
    },
  },
  {
    value: 'tagged',
    get label(): string {
      return tx('vlans', 'bridge.tagged');
    },
    get title(): string {
      return tx('vlans', 'portRoles.forAManagedSwitchOrAccessPoint');
    },
  },
] as const satisfies readonly { value: Role; label: string; title?: string }[];

export function PortRoles({
  ports,
  vlans,
  vkey,
  name,
  links,
  elsewhere,
  onChange,
}: {
  ports: readonly PortInfo[];
  vlans: readonly VlanEntry[];
  /** the network's VLAN */
  vkey: string;
  /** a VLAN's name, by key */
  name: (key: string) => string;
  links: Readonly<Record<string, PortLink>> | undefined;
  /** ports another bridge has, by port: what has it */
  elsewhere: Readonly<Record<string, string>>;
  onChange: (vlans: VlanEntry[]) => void;
}): ReactElement {
  return (
    <ul className="divide-y rounded-lg border">
      {ports.map((p) => {
        const role = roleOf(vlans, vkey, p.device);
        const others = vlans.filter((v) => v.key !== vkey);
        const view = portView(p.device, others);
        const link = links?.[p.device];
        const taken = elsewhere[p.device];
        return (
          <li key={p.device} className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 px-3.5 py-2.5">
            <div className="flex min-w-0 flex-col">
              <span className="flex items-center gap-2 text-sm font-medium">
                <span
                  className={link?.up === true ? 'size-2 rounded-full bg-success' : 'size-2 rounded-full bg-muted-foreground/40'}
                  aria-hidden
                />
                {p.label}
                <span className="sr-only">
                  {link?.up === true ? tx('vlans', 'portRoles.connected') : tx('vlans', 'portRoles.nothingPluggedIn')}
                </span>
              </span>
              <span className="truncate text-xs text-muted-foreground">
                {taken !== undefined
                  ? tx('vlans', 'portRoles.usedByChangeItInLuCI', { taken })
                  : view.mode === 'off'
                    ? tx('vlans', 'portRoles.nothingElseOnIt')
                    : tx('vlans', 'portRoles.also', { value: portText(view, name) })}
              </span>
            </div>
            {taken === undefined && (
              <Segmented
                label={tx('vlans', 'portRoles.onThisNetwork', { label: p.label })}
                size="xs"
                value={role}
                options={ROLES}
                onChange={(r) => {
                  onChange(withRole(vlans, vkey, p.device, r));
                }}
              />
            )}
          </li>
        );
      })}
    </ul>
  );
}
