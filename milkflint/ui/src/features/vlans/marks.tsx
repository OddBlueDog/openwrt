import { tx } from '@/i18n/core';
// The marks the Subnets boxes, the port table and the map share, so a port
// reads the same in all three: a solid box is untagged (a device plugged in
// there is on it), a dashed one with a T is tagged (for a switch or access
// point). A VLAN's colour is only ever beside its number or name.
import { EthernetPortIcon, LockIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { cn } from '@/lib/utils';
import { inkOf, roleClass, roleLetter, roleText } from './ink';
import type { PortMark, Tint } from './views';

/** "VLAN 20" with its colour, and a lock on the main network's. */
export function VlanChip({ vid, tint, locked = false }: { vid: string; tint: Tint; locked?: boolean }): ReactElement {
  return (
    <span
      className="inline-flex h-6 shrink-0 items-center gap-1.5 rounded-md bg-muted px-2 text-xs font-medium whitespace-nowrap tabular"
      title={locked ? tx('vlans', 'subnetsTab.theMainNetworksVLANFixedHereThe') : undefined}
    >
      <span className={cn('size-2 rounded-full', inkOf(tint).fill)} aria-hidden="true" />
      VLAN {vid}
      {locked && <LockIcon className="size-3 text-muted-foreground" aria-label={tx('vlans', 'subnetsTab.fixed')} />}
    </span>
  );
}

/** A port as a box with its socket and its name under it. */
export function PortTile({ mark, tint }: { mark: PortMark; tint: Tint }): ReactElement {
  return (
    <span className="flex min-w-0 flex-col items-center gap-1">
      <span className={cn('flex h-9 w-full max-w-12 items-center justify-center gap-1 rounded-lg', roleClass(mark.role, tint))}>
        <EthernetPortIcon className={cn('size-4 shrink-0', mark.role === 'off' && 'opacity-60')} aria-hidden="true" />
        {mark.role === 'tagged' && (
          <span className="text-xs font-semibold" aria-hidden="true">
            {roleLetter(mark.role)}
          </span>
        )}
      </span>
      <span className={cn('max-w-full truncate text-xs', mark.role === 'off' ? 'text-muted-foreground' : 'font-medium')}>
        {mark.label}
      </span>
      <span className="sr-only"> {roleText(mark.role)}</span>
    </span>
  );
}
