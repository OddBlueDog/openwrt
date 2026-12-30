import { tx } from '@/i18n/core';
// Target Wake Time on each band now: which devices can ask for it, the agreements
// the radio has, and how requests have gone. Its settings are above it, on the
// Wi-Fi driver page's Target Wake Time card.
import type { ReactElement } from 'react';
import { Button } from '@/components/ui/button';
import type { TwtStatus } from '@/lib/api/wireless';
import { useLive } from '@/lib/query/use-live';
import type { TwtBand as Band } from './api';
import { useEndTwt, wifiQueries } from './queries';
import { twtScheduleLabel } from './twt';

function bandLabel(band: string): string {
  return band === '2g' ? '2.4 GHz' : band === '5g' ? '5 GHz' : band === '6g' ? '6 GHz' : band;
}

function requests(t: TwtStatus): string | undefined {
  const c = t.counters;
  if (c === null) return undefined;
  const offered = c.alternate + c.dictate;
  const parts = [
    c.accepted > 0 ? tx('wifi', 'twt.agreed', { count: c.accepted }) : undefined,
    offered > 0 ? tx('wifi', 'twtCard.offeredOtherTerms', { offered: String(offered) }) : undefined,
    c.rejected > 0 ? tx('wifi', 'twtCard.turnedDown', { rejected: String(c.rejected) }) : undefined,
    c.lost > 0 ? tx('wifi', 'twtCard.endedByARadioRestart', { lost: String(c.lost) }) : undefined,
  ].filter((p) => p !== undefined);
  return parts.length === 0
    ? tx('wifi', 'twt.requests.none')
    : tx('wifi', 'twtCard.sinceTheRadioStarted', { value: parts.join(', ') });
}

function BandStatus({ band, names }: { band: Band; names: ReadonlyMap<string, string> }): ReactElement {
  const endAgreement = useEndTwt();
  const t = band.twt;

  if (t === undefined || band.device === undefined) {
    return <p className="text-sm text-muted-foreground">{tx('wifi', 'unknownFirmware')}</p>;
  }
  if (!t.running) return <p className="text-sm text-muted-foreground">{tx('wifi', 'twt.off')}</p>;
  if (!t.offered) return <p className="text-sm text-muted-foreground">{tx('wifi', 'twt.notOffered')}</p>;

  const device = band.device;
  const end = (mac: string, flow: number): void => {
    endAgreement.mutate({ device, mac, flow });
  };
  const error =
    endAgreement.error === null
      ? undefined
      : endAgreement.error.message === ''
        ? tx('wifi', 'twt.endFailed')
        : endAgreement.error.message;
  const line = requests(t);

  return (
    <>
      <p className="text-sm">
        {t.stations === 0
          ? tx('wifi', 'twt.noDevices')
          : tx('wifi', 'twtCard.ofConnectedCanAskForIt', {
              length: String(t.capable.length),
              stations: String(t.stations),
              value: t.stations === 1 ? tx('wifi', 'twtCard.deviceSaysIt') : tx('wifi', 'twtCard.devicesSayThey'),
            })}
      </p>
      {t.agreements.length > 0 && (
        <ul className="flex flex-col gap-2">
          {t.agreements.map((a) => (
            <li key={`${a.sta}-${String(a.id)}`} className="flex flex-wrap items-center justify-between gap-2 text-sm">
              <div className="flex min-w-0 flex-col">
                <span className="truncate font-medium">{names.get(a.sta) ?? a.sta}</span>
                <span className="text-xs text-muted-foreground">
                  {twtScheduleLabel(a.interval_us, a.wake_us)}
                  {a.announced === 1 ? tx('wifi', 'twtCard.saysWhenItsAwake') : ''}
                  {a.trigger === 1 ? tx('wifi', 'twtCard.sendsWhenAsked') : ''}
                </span>
              </div>
              <Button
                variant="outline"
                size="sm"
                onClick={() => {
                  end(a.sta, a.id);
                }}
              >
                {tx('wifi', 'twt.end')}
              </Button>
            </li>
          ))}
        </ul>
      )}
      {line !== undefined && <p className="text-xs text-muted-foreground">{line}</p>}
      {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
    </>
  );
}

/** Target Wake Time on each band now, for the card on the Wi-Fi driver page, under its settings. */
export function TwtLive(): ReactElement {
  const { data } = useLive(wifiQueries.twt());
  if (data === undefined) return <p className="text-sm text-muted-foreground">{tx('wifi', 'twt.reading')}</p>;
  const order = (band: string): number => ['2g', '5g', '6g'].indexOf(band);
  const bands = [...data.bands].sort((a, b) => order(a.band) - order(b.band));
  return (
    // the bands side by side like the settings above, each under its own hairline: no boxes
    <div className="@container">
      <div className="grid gap-x-8 gap-y-5 @min-[44rem]:grid-cols-2">
        {bands.map((b) => (
          <div key={b.radio} className="flex min-w-0 flex-col gap-2">
            <h4 className="border-b pb-2 text-sm font-semibold">{bandLabel(b.band)}</h4>
            <BandStatus band={b} names={data.names} />
          </div>
        ))}
      </div>
    </div>
  );
}
