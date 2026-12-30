import { tx } from '@/i18n/core';
import { useMacVendor } from '@/lib/mac-vendor';
// A device's addresses under its name, each with its copy button: its IPv4
// address and MAC on one line (All devices, Data usage), and what a search
// found that the line doesn't show (an IPv6 address, a DUID, or a fixed
// address on another network) under it.
import type { ReactElement } from 'react';
import { CopyButton } from '@/components/copy-button';
import { deviceLabel, type HiddenMatch } from './model';

/** What a search found, as its line says it and its copy button names it. */
const FOUND: Readonly<Record<HiddenMatch['label'], { shown: string; copy: string }>> = {
  IPv6: {
    shown: 'IPv6',
    get copy(): string {
      return tx('clients', 'addresses.iPv6Address');
    },
  },
  DUID: { shown: 'DUID', copy: 'DUID' },
  Fixed: {
    get shown(): string {
      return tx('clients', 'addresses.fixedAddress');
    },
    get copy(): string {
      return tx('clients', 'addresses.fixedAddress2');
    },
  },
};

function Copyable({ value, label }: { value: string; label: string }): ReactElement {
  return (
    <span className="inline-flex items-center gap-1">
      <span className="font-mono">{value}</span>
      <CopyButton value={value} label={label} />
    </span>
  );
}

/**
 * "192.168.1.20 · aa:bb:…", each with a copy button labelled by the device's
 * name; without an address, `noIp` in its place (or just the MAC), and
 * `found` on a line of its own under it.
 */
export function DeviceAddresses({
  name,
  ip,
  mac,
  noIp,
  found,
}: {
  name: string | undefined;
  ip: string | undefined;
  mac: string;
  noIp?: string;
  found?: HiddenMatch | undefined;
}): ReactElement {
  const label = deviceLabel(name);
  const vendor = useMacVendor(mac);
  return (
    <span className="flex min-w-0 flex-col gap-0.5 text-xs break-all text-muted-foreground">
      <span className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
        {ip !== undefined ? (
          <Copyable value={ip} label={tx('clients', 'addresses.iPAddress', { label })} />
        ) : (
          noIp !== undefined && <span>{noIp}</span>
        )}
        {(ip !== undefined || noIp !== undefined) && <span aria-hidden="true">·</span>}
        <Copyable value={mac} label={tx('clients', 'addresses.mACAddress', { label })} />
      </span>
      {vendor !== undefined && <span className="break-normal wrap-anywhere">{vendor}</span>}
      {found !== undefined && (
        <span className="flex flex-wrap items-center gap-x-1.5">
          <span>{FOUND[found.label].shown}</span>
          <Copyable value={found.value} label={`${label} ${FOUND[found.label].copy}`} />
        </span>
      )}
    </span>
  );
}
