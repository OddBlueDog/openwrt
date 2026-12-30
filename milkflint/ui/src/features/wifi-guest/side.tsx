import { useT } from '@/i18n';
// The devices on a guest network now: each one's address, band, signal and
// time connected, strongest first.
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { SignalReading } from '@/components/charts/signal-bars';
import { Card } from '@/components/ui/card';
import { formatDuration } from '@/lib/format';
import type { Guest } from './api';

/** A guest's address (in mono, an identifier), then its band and time connected. */
function GuestLine({ ip, rest }: { ip: string | undefined; rest: readonly (string | undefined)[] }): ReactElement {
  const words = rest.filter((x) => x !== undefined).join(' · ');
  return (
    <div className="truncate text-xs text-muted-foreground tabular">
      {ip !== undefined && <span className="font-mono">{ip}</span>}
      {ip !== undefined && words !== '' && ' · '}
      {words}
    </div>
  );
}

export function ConnectedNow({ guests, on }: { guests: readonly Guest[] | undefined; on: boolean }): ReactElement {
  const t = useT('wifi-guest');
  return (
    <Card className="gap-0">
      <CardHeading
        title={t('connected.title')}
        status={
          guests === undefined
            ? t('connected.looking')
            : guests.length === 0
              ? on
                ? t('connected.none')
                : t('connected.off')
              : t('connected.count', { n: guests.length })
        }
      />
      {guests !== undefined && guests.length > 0 && (
        <ul className="mt-3 divide-y border-t">
          {guests.map((g) => (
            <li key={g.mac} className="flex flex-col gap-0.5 px-5 py-2.5">
              <div className="flex items-center justify-between gap-3">
                <span className="min-w-0 truncate text-sm font-medium">{g.name ?? g.mac}</span>
                <SignalReading dbm={g.signal} snr={g.snr} className="shrink-0" />
              </div>
              <GuestLine ip={g.ip} rest={[g.band, g.connected === undefined ? undefined : formatDuration(g.connected)]} />
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}
