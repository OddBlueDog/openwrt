import { tx } from '@/i18n';
// Guest Wi-Fi's opening answer: each guest network, on or off (a switch that
// applies at once), the name it broadcasts on which bands, the devices on it
// now, its speed limit and the QR code to join, with Edit for every setting
// (the same sheet Subnets & VLANs opens). The other subnets with Wi-Fi of
// their own get the same list, under Other networks.
import { PencilIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Switch } from '@/components/ui/switch';
import type { ExtraId } from '../networks';
import { joinCodesOf, type VnetForm } from '../vlans/vnet';
import type { Guest } from './api';
import { JoinButton } from './join-button';
import type { Radio } from './model';
import { limitSummary, wifiSummary } from './summary';

function devicesText(guests: readonly Guest[] | undefined, on: boolean): string {
  if (!on) return tx('wifi-guest', 'overview.offAir');
  if (guests === undefined) return '…';
  return guests.length === 0
    ? tx('wifi-guest', 'overview.noDevices')
    : tx('wifi-guest', 'overview.devices', { n: guests.length });
}

export function GuestList({
  title,
  description,
  status,
  nets,
  radios,
  guests,
  busy,
  onToggle,
  onEdit,
}: {
  title: string;
  /** what the list is for: behind a "?" when the theme keeps explanations on request */
  description: string;
  /** a line that always shows */
  status?: ReactNode;
  /** the networks as saved */
  nets: readonly VnetForm[];
  radios: readonly Radio[];
  /** the devices on each network now; undefined until the first look */
  guests: Partial<Record<ExtraId, readonly Guest[]>> | undefined;
  /** a save is on its way: the switches wait */
  busy: boolean;
  onToggle: (id: ExtraId, on: boolean) => void;
  onEdit: (id: ExtraId) => void;
}): ReactElement {
  return (
    <Card className="gap-0 pb-0">
      <CardHeading title={title} description={description} status={status} />
      <ul className="mt-4 divide-y border-t">
        {nets.map((f) => {
          const label = f.label.trim() === '' ? f.id : f.label.trim();
          const limit = limitSummary(f);
          return (
            <li key={f.id} className="flex flex-wrap items-center gap-x-4 gap-y-3 px-5 py-3.5 sm:flex-nowrap">
              <div className="grid min-w-0 flex-1 gap-1 sm:grid-cols-[minmax(0,1fr)_10rem] sm:items-center sm:gap-4">
                <span className="flex min-w-0 flex-col gap-1">
                  <span className="flex flex-wrap items-center gap-2">
                    <span className="font-medium">{label}</span>
                    {f.wifi.enabled ? (
                      <Badge variant="success">{tx('wifi-guest', 'overview.on')}</Badge>
                    ) : (
                      <Badge variant="outline">{tx('wifi-guest', 'summary.off')}</Badge>
                    )}
                    {f.wifi.enabled && f.wifi.hidden && (
                      <Badge variant="outline">{tx('wifi-guest', 'overview.nameHidden')}</Badge>
                    )}
                  </span>
                  <span className="text-sm break-words text-muted-foreground sm:truncate">
                    {wifiSummary(f, radios)}
                    {limit !== undefined && ` · ${limit}`}
                  </span>
                </span>
                <span className="text-sm tabular sm:text-right">{devicesText(guests?.[f.id], f.wifi.enabled)}</span>
              </div>
              <div className="flex items-center gap-2">
                <JoinButton label={label} codes={joinCodesOf(f, radios)} />
                <Switch
                  checked={f.wifi.enabled}
                  disabled={busy}
                  aria-label={tx('wifi-guest', 'settings.switch', { label })}
                  onCheckedChange={(on) => {
                    onToggle(f.id, on);
                  }}
                />
                <Button
                  variant="outline"
                  size="sm"
                  aria-label={tx('wifi-guest', 'overview.edit', { label })}
                  onClick={() => {
                    onEdit(f.id);
                  }}
                >
                  <PencilIcon /> {tx('wifi-guest', 'overview.edit2')}
                </Button>
              </div>
            </li>
          );
        })}
      </ul>
    </Card>
  );
}
