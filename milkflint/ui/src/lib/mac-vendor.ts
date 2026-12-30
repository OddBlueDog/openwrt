// IEEE's public MA-L, MA-M, MA-S and IAB assignments. The browser reads one
// local asset, without sending an address or even a prefix to a service.
// Refresh the snapshot with ui/scripts/mac-vendors.py.
import { useQuery } from '@tanstack/react-query';
import { isPrivateMac } from './api/network';
import { staticQuery } from './query/options';
import { isMac } from './schemas';

type Vendors = ReadonlyMap<string, string>;

export function parseVendors(text: string): Vendors {
  const vendors = new Map<string, string>();
  for (const line of text.split('\n')) {
    const tab = line.indexOf('\t');
    if (tab > 0) vendors.set(line.slice(0, tab), line.slice(tab + 1));
  }
  return vendors;
}

function assigned(mac: string | undefined): mac is string {
  return (
    mac !== undefined &&
    isMac(mac) &&
    mac !== '00:00:00:00:00:00' &&
    !isPrivateMac(mac) &&
    (parseInt(mac.slice(0, 2), 16) & 1) === 0
  );
}

export function macVendor(mac: string | undefined, vendors: Vendors | undefined): string | undefined {
  if (vendors === undefined || !assigned(mac)) return undefined;
  const key = mac.replaceAll(':', '').toUpperCase();
  return vendors.get(key.slice(0, 9)) ?? vendors.get(key.slice(0, 7)) ?? vendors.get(key.slice(0, 6));
}

const registry = staticQuery(['mac-vendors'], async () => {
  const res = await fetch(new URL('./mac-vendors.gz', import.meta.url), { mode: 'same-origin', redirect: 'error' });
  if (!res.ok || !res.body) throw new Error('MAC vendor list unavailable');
  // Some HTTP servers mark .gz as encoded, so the browser has already
  // decompressed it. OpenWrt's uhttpd serves the compressed bytes.
  const data =
    res.headers.get('content-encoding') === 'gzip' ? res : new Response(res.body.pipeThrough(new DecompressionStream('gzip')));
  return parseVendors(await data.text());
});

export function useMacVendors(enabled = true): Vendors | undefined {
  return useQuery({ ...registry, enabled, retryOnMount: false, staleTime: 'static' }).data;
}

export function useMacVendor(mac: string | undefined): string | undefined {
  return macVendor(mac, useMacVendors(assigned(mac)));
}
