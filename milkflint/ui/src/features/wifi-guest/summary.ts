import { listFormat } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// A guest network in a line, for Guest Wi-Fi's list: the Wi-Fi name on which
// bands, and its speed limit.
import type { VnetForm } from '../vlans/vnet';
import { bandLabel, type Radio } from './model';

/** "Home-Guest on 2.4 and 5 GHz", "A on 2.4 GHz, B on 5 GHz", "On no band" or "Off". */
export function wifiSummary(f: Pick<VnetForm, 'wifi'>, radios: readonly Radio[]): string {
  if (!f.wifi.enabled) return tx('wifi-guest', 'summary.off');
  const on = radios.filter((r) => f.wifi.bands[r.name] === true);
  if (on.length === 0) return tx('wifi-guest', 'summary.noBand');
  const name = (r: Radio): string => (f.wifi.same ? f.wifi.creds.ssid : (f.wifi.own[r.name]?.ssid ?? f.wifi.creds.ssid));
  const names = [...new Set(on.map(name))];
  if (names.length === 1)
    return tx('wifi-guest', 'summary.onBands', {
      name: names[0] ?? '',
      bands: listFormat().format(on.map((r) => bandLabel(r.band))),
    });
  return on.map((r) => tx('wifi-guest', 'summary.onBands', { name: name(r), bands: bandLabel(r.band) })).join(', ');
}

/** "Limited to 20 down, 5 up Mbit/s", or nothing without a limit. */
export function limitSummary(f: Pick<VnetForm, 'downMbit' | 'upMbit'>): string | undefined {
  const down = f.downMbit === '' ? undefined : tx('wifi-guest', 'summary.down', { speed: f.downMbit });
  const up = f.upMbit === '' ? undefined : tx('wifi-guest', 'summary.up', { speed: f.upMbit });
  const ways = [down, up].filter((x) => x !== undefined);
  return ways.length === 0 ? undefined : tx('wifi-guest', 'summary.limitedToMbitS', { value: ways.join(', ') });
}
