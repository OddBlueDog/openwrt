import { tx } from '@/i18n/core';
// What the Firewall and Port forwards pages' tables share (rules, port
// forwards, zones, NAT): their group headers (DataTable draws the row or
// card section around one), the small cells, and the on/off switch each row
// has.
import {
  ArrowRightIcon,
  CircleCheckIcon,
  CircleSlashIcon,
  CircleXIcon,
  GlobeIcon,
  GlobeLockIcon,
  HouseIcon,
  type LucideIcon,
  NetworkIcon,
  RouterIcon,
  WifiIcon,
} from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { href } from '@/lib/router';
import { cn } from '@/lib/utils';
import type { FeatureId } from '../ids';
import { OVPN, SERVER } from '../remote-access/sections';
import { TAILSCALE } from '../tailscale/sections';
import { isTunnelName } from '../vpn-client/sections';
import { isGuestNetwork } from '../wifi-guest/guest';
import { verdictLabel } from './model';

export function ZoneIcon({ name }: { name: string }): ReactElement {
  const Icon =
    name === ''
      ? RouterIcon
      : name === 'lan'
        ? HouseIcon
        : name === 'wan' || name === '*'
          ? GlobeIcon
          : isGuestNetwork(name)
            ? WifiIcon
            : isTunnelName(name) || name === SERVER || name === OVPN || name === TAILSCALE
              ? GlobeLockIcon
              : NetworkIcon;
  return <Icon className="size-4 shrink-0 text-muted-foreground" />;
}

export function Verdict({ target, off = false }: { target: string; off?: boolean }): ReactElement {
  const Icon =
    target === 'ACCEPT' ? CircleCheckIcon : target === 'REJECT' ? CircleXIcon : target === 'DROP' ? CircleSlashIcon : undefined;
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 text-xs font-medium capitalize',
        off || Icon === undefined ? 'text-muted-foreground' : target === 'ACCEPT' ? 'text-success' : 'text-destructive',
      )}
    >
      {Icon !== undefined && <Icon className="size-3.5" />}
      {verdictLabel(target)}
    </span>
  );
}

export function RouterPill(): ReactElement {
  return (
    <span className="rounded inline-flex items-center gap-1 border border-primary/30 bg-primary-subtle px-1.5 py-px text-xs text-primary-subtle-foreground">
      <RouterIcon className="size-3" /> {tx('firewall', 'table.routerPill')}
    </span>
  );
}

/** An icon and a name or address, cut short when long (whole in its tooltip); `mono` for an address, a MAC address or a zone, not a device's name. */
export function Who({
  icon: Icon,
  children,
  title,
  mono = false,
}: {
  icon: LucideIcon;
  children: ReactNode;
  title?: string | undefined;
  mono?: boolean;
}): ReactElement {
  return (
    <span className="inline-flex max-w-44 min-w-0 items-center gap-1.5 truncate" title={title}>
      <Icon className="size-3.5 shrink-0 text-muted-foreground" />
      <span className={cn('truncate text-xs', mono && 'font-mono')}>{children}</span>
    </span>
  );
}

/** "Off" in words beside a row's name: the row's state never rests on colour or the switch alone. */
export function OffBadge(): ReactElement {
  return (
    <Badge variant="outline" className="h-5 px-2 font-normal">
      {tx('firewall', 'table.off')}
    </Badge>
  );
}

/** Who made a row: OpenWrt (its standard rules) or another MilkFlint page (a link to it). */
export function OriginMark({
  origin,
  to,
}: {
  origin: 'openwrt' | { page: FeatureId; title: string };
  /** where it links: the page, or a place on it */
  to?: string;
}): ReactElement {
  if (origin === 'openwrt') {
    return (
      <Badge variant="secondary" className="h-5 px-2 font-normal" title={tx('firewall', 'table.origin.openwrt')}>
        OpenWrt
      </Badge>
    );
  }
  return (
    <a
      href={to ?? href(origin.page)}
      className="inline-flex h-5 items-center rounded-full bg-primary-subtle px-2 text-xs whitespace-nowrap text-primary-subtle-foreground underline-offset-4 hover:underline"
      title={tx('firewall', 'tableParts.madeByThePage', { title: origin.title })}
    >
      {origin.title}
    </a>
  );
}

/** "Internet → Router", with the arrow read out as "to". */
export function Path({ from, to }: { from: ReactNode; to: ReactNode }): ReactElement {
  return (
    <>
      <span className="font-medium">{from}</span>
      <ArrowRightIcon className="size-3.5 shrink-0 text-muted-foreground" aria-label={tx('firewall', 'table.to')} />
      <span className="font-medium">{to}</span>
    </>
  );
}

/** A group's header: its title and size on the left, an action on the right. */
export function GroupHeader({
  title,
  size,
  action,
}: {
  title: ReactNode;
  /** The localised count and noun, left out for a group of one kind. */
  size?: string;
  action?: ReactNode;
}): ReactElement {
  return (
    <div className="flex min-h-7 items-center justify-between gap-2">
      <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 text-sm">
        {title}
        {size !== undefined && <span className="text-xs text-muted-foreground">· {size}</span>}
      </span>
      {action}
    </div>
  );
}

/** A small action in a group header, like "Add rule". */
export function HeaderButton({
  children,
  disabled,
  onClick,
}: {
  children: ReactNode;
  disabled?: boolean;
  onClick: () => void;
}): ReactElement {
  return (
    <Button
      variant="ghost"
      size="sm"
      className="h-7 shrink-0 text-xs text-muted-foreground hover:text-foreground"
      disabled={disabled}
      onClick={onClick}
    >
      {children}
    </Button>
  );
}

/** On or off, as a switch named after its row. While a save is applying it's locked (dashed), which reads apart from off. */
export function OnSwitch({
  on,
  name,
  disabled,
  onToggle,
}: {
  on: boolean;
  name: string;
  disabled: boolean;
  onToggle: () => void;
}): ReactElement {
  return (
    <Switch checked={on} aria-label={tx('firewall', 'table.onSwitch', { name })} disabled={disabled} onCheckedChange={onToggle} />
  );
}

/** A row's icon action (edit, delete). */
export function RowButton({
  label,
  icon: Icon,
  disabled,
  onClick,
}: {
  label: string;
  icon: LucideIcon;
  disabled?: boolean;
  onClick: () => void;
}): ReactElement {
  return (
    <Button
      variant="ghost"
      size="icon"
      className="size-8 text-muted-foreground hover:text-foreground"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
    >
      <Icon />
    </Button>
  );
}
