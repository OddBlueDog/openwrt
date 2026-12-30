import { tx } from '@/i18n/core';
// The ports and VLANs as a managed switch shows them (IEEE 802.1Q
// membership): a column per port under its socket and link, a row per VLAN,
// each cell untagged, tagged or not a member, and last the VLAN each port's
// untagged frames join (its PVID). A port or a VLAN opens its sheet.
import { EthernetPortIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Card } from '@/components/ui/card';
import { cn } from '@/lib/utils';
import { speedText } from '../dashboard/ports';
import type { PortLink } from './api';
import { memberText, type PortInfo, type VlanEntry } from './bridge';
import { inkOf, roleClass, roleLetter } from './ink';
import type { Member } from './ports';
import type { Tint } from './views';

function linkText(link: PortLink | undefined): string {
  if (link?.up !== true) return tx('vlans', 'portPicker.unplugged');
  return link.mbit === undefined ? tx('vlans', 'portPicker.connected') : speedText(link.mbit);
}

function PortHead({ port, link, onOpen }: { port: PortInfo; link: PortLink | undefined; onOpen: () => void }): ReactElement {
  return (
    <button
      type="button"
      onClick={onOpen}
      className="flex w-full cursor-pointer flex-col items-center gap-1 rounded-lg px-0.5 py-2 transition-colors duration-fast hover:bg-accent"
    >
      <span className="grid size-9 place-items-center rounded-lg border bg-card">
        <EthernetPortIcon className={cn('size-5', link?.up !== true && 'text-muted-foreground opacity-60')} aria-hidden="true" />
      </span>
      <span className="text-xs font-medium whitespace-nowrap text-foreground sm:text-sm">{port.label}</span>
      <span className="flex items-center gap-1.5 text-xs font-normal whitespace-nowrap text-muted-foreground">
        <span
          className={cn('size-2 shrink-0 rounded-full', link?.up === true ? 'bg-success' : 'bg-muted-foreground/40')}
          aria-hidden="true"
        />
        <span className="sr-only sm:not-sr-only">{linkText(link)}</span>
      </span>
    </button>
  );
}

function Cell({ member, tint }: { member: Member | undefined; tint: Tint }): ReactElement {
  if (member === undefined)
    return (
      <span className="text-muted-foreground/60">
        <span aria-hidden="true">–</span>
        <span className="sr-only">{tx('vlans', 'bridge.notAMember')}</span>
      </span>
    );
  const role = member.tagged ? 'tagged' : 'untagged';
  return (
    <span
      title={memberText(member)}
      className={cn('mx-auto grid size-8 place-items-center rounded-md text-sm font-semibold', roleClass(role, tint))}
    >
      <span aria-hidden="true">{roleLetter(role)}</span>
      <span className="sr-only">{memberText(member)}</span>
    </span>
  );
}

export function PortTable({
  ports,
  vlans,
  tints,
  name,
  status,
  actions,
  links,
  elsewhere,
  onPort,
  onVlan,
}: {
  ports: readonly PortInfo[];
  /** by VLAN ID */
  vlans: readonly VlanEntry[];
  tints: Readonly<Record<string, Tint>>;
  name: (key: string) => string;
  /** said under the heading: that one network is on every port, say */
  status: string | undefined;
  actions: ReactNode;
  links: Readonly<Record<string, PortLink>> | undefined;
  /** ports another bridge has, by port: what has it */
  elsewhere: Readonly<Record<string, string>>;
  onPort: (port: PortInfo) => void;
  onVlan: (v: VlanEntry) => void;
}): ReactElement {
  const away = ports.filter((p) => elsewhere[p.device] !== undefined);
  return (
    <Card className="pb-0">
      <CardHeading
        title={tx('vlans', 'portTable.portsAndVlans')}
        description={tx('vlans', 'portTable.description')}
        status={status}
        action={actions}
      />
      <div className="relative overflow-x-auto">
        <table className="w-full table-fixed border-separate border-spacing-0 text-sm" aria-label={tx('vlans', 'tabs.vLANs')}>
          <colgroup>
            <col className="w-28 sm:w-56" />
            {ports.map((p) => (
              <col key={p.device} className="min-w-12" />
            ))}
          </colgroup>
          <thead className="bg-muted/50">
            <tr>
              <th
                scope="col"
                className="border-y px-3 py-2 text-left align-bottom text-xs font-medium text-muted-foreground sm:px-5"
              >
                VLAN
              </th>
              {ports.map((p) => (
                <th key={p.device} scope="col" className="border-y px-0.5 py-1 align-top sm:px-1">
                  <PortHead
                    port={p}
                    link={links?.[p.device]}
                    onOpen={() => {
                      onPort(p);
                    }}
                  />
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {vlans.map((v) => (
              <tr key={v.key} className="transition-colors duration-fast hover:bg-muted/40">
                <th scope="row" className="border-b p-0 text-left font-normal">
                  <button
                    type="button"
                    onClick={() => {
                      onVlan(v);
                    }}
                    className="flex w-full min-w-0 cursor-pointer items-start gap-2 px-3 py-3 text-left sm:gap-2.5 sm:px-5"
                  >
                    <span className={cn('mt-1.5 size-2 shrink-0 rounded-full', inkOf(tints[v.key]).fill)} aria-hidden="true" />
                    <span className="flex min-w-0 flex-col">
                      <span className="font-medium whitespace-nowrap tabular">VLAN {v.vid}</span>
                      <span className="truncate text-xs text-muted-foreground">{name(v.key)}</span>
                      {v.owner.kind === 'none' && (
                        <span className="hidden truncate text-xs text-muted-foreground sm:block">
                          {v.local ? tx('vlans', 'vlansTab.theRouterIsOnIt') : tx('vlans', 'vlansTab.passesBetweenPorts')}
                        </span>
                      )}
                    </span>
                  </button>
                </th>
                {ports.map((p) => (
                  <td key={p.device} className="border-b px-0.5 text-center">
                    <Cell member={v.members[p.device]} tint={tints[v.key]} />
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
          <tfoot>
            <tr>
              <th scope="row" className="px-3 py-3 text-left text-xs font-normal text-muted-foreground sm:px-5">
                {tx('vlans', 'portTable.pvid')}
              </th>
              {ports.map((p) => (
                <td key={p.device} className="px-0.5 text-center font-medium tabular">
                  {vlans.find((v) => v.members[p.device]?.pvid === true)?.vid ?? (
                    <span className="text-muted-foreground/60">–</span>
                  )}
                </td>
              ))}
            </tr>
          </tfoot>
        </table>
      </div>
      <div className="-mt-4 flex flex-col gap-2 border-t px-5 py-4 text-xs text-muted-foreground">
        <PortLegend />
        {away.map((p) => (
          <p key={p.device}>
            {p.label}: {tx('vlans', 'portRoles.usedByChangeItInLuCI', { taken: elsewhere[p.device] ?? '' })}
          </p>
        ))}
      </div>
    </Card>
  );
}

/** What solid and dashed mean, under the table and the map. */
export function PortLegend(): ReactElement {
  const item = (role: 'untagged' | 'tagged', text: string): ReactElement => (
    <li className="flex items-center gap-2">
      <span
        className={cn('grid size-6 shrink-0 place-items-center rounded-md font-semibold', roleClass(role, undefined))}
        aria-hidden="true"
      >
        {roleLetter(role)}
      </span>
      {text}
    </li>
  );
  return (
    <ul className="flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:gap-x-6">
      {item('untagged', tx('vlans', 'portTable.untaggedMeans'))}
      {item('tagged', tx('vlans', 'portTable.taggedMeans'))}
    </ul>
  );
}
