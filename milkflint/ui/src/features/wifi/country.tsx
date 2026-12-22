// The Wi-Fi country, searchable, with what that country's law lets Wi-Fi
// do (Linux's regulatory database, read on the router for any country).
import { MapPinCheckIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useMemo } from 'react';
import { type Column, DataTable } from '@/components/data-table';
import { Field } from '@/components/field';
import { type SearchOption, SearchSelect } from '@/components/search-select';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardTitle } from '@/components/ui/card';
import { useLive } from '@/lib/query/use-live';
import type { Country, RegRule } from '@/lib/api/wireless';
import { wifiQueries } from './queries';
import { explain } from '@/components/explain';
import { Note } from '@/components/note';
import { cn } from '@/lib/utils';
import { bandLabel, countryHere, type RadioCountry } from './model';

/** Names people search by that aren't in the list's own names. */
const aliases: Record<string, string> = {
  GB: 'uk britain great britain england scotland wales northern ireland',
  US: 'usa america united states',
  AE: 'uae emirates dubai',
  NL: 'holland',
  KR: 'south korea',
  CZ: 'czech republic czechia',
  RU: 'russia',
  TW: 'taiwan',
};

const bands: Record<string, { label: string; from: number; to: number; channels: [number, number][] }> = {
  '2g': {
    label: '2.4 GHz',
    from: 2400,
    to: 2500,
    channels: [...Array.from({ length: 13 }, (_, i): [number, number] => [i + 1, 2412 + 5 * i]), [14, 2484]],
  },
  '5g': {
    label: '5 GHz',
    from: 5150,
    to: 5925,
    // 20 MHz channels: 36–64, 100–144, 149–177 (centre = 5000 + 5 × channel)
    channels: [
      ...Array.from({ length: 8 }, (_, i) => 36 + 4 * i),
      ...Array.from({ length: 12 }, (_, i) => 100 + 4 * i),
      ...Array.from({ length: 8 }, (_, i) => 149 + 4 * i),
    ].map((ch): [number, number] => [ch, 5000 + 5 * ch]),
  },
  '6g': {
    label: '6 GHz',
    from: 5925,
    to: 7125,
    channels: Array.from({ length: 59 }, (_, i): [number, number] => [1 + 4 * i, 5955 + 20 * i]),
  },
};

/** "36–48, 52–64": the 20 MHz channels that fit in a rule's range. */
function channelRanges(band: string, rule: RegRule): string {
  const step = band === '2g' ? 1 : 4;
  // 144 → 149 isn't a step of 4, so 100–144 and 149–165 stay separate
  const fit = (bands[band]?.channels ?? []).filter(([, mhz]) => mhz - 10 >= rule.start && mhz + 10 <= rule.end).map(([ch]) => ch);
  const runs: string[] = [];
  let first: number | undefined;
  let last: number | undefined;
  for (const ch of [...fit, Number.NaN]) {
    if (first !== undefined && last !== undefined && ch === last + step) {
      last = ch;
      continue;
    }
    if (first !== undefined && last !== undefined) runs.push(first === last ? String(first) : `${String(first)}–${String(last)}`);
    first = last = Number.isNaN(ch) ? undefined : ch;
  }
  return runs.join(', ');
}

// The radar-detection (DFS) standard a country's rules follow: many countries
// adopt one of these three rather than their own (the channels and power are
// still the country's).
const regionNames: Record<string, string> = {
  ETSI: 'the European ETSI standard, which many countries use',
  FCC: 'the US FCC standard, which many countries use',
  JP: 'Japan’s own standard',
};

/** A rule of a country's, on the band it's listed under (a rule can reach into two). */
interface BandRule {
  band: string;
  rule: RegRule;
}

// one compact table for every band, a group each: channels, the most power, the widest width, and what's special;
// its cells tight, for a phone
const CELL = 'px-2 py-1.5 first:pl-3 last:pr-3';
const columns: readonly Column<BandRule>[] = [
  {
    label: 'Channels',
    className: CELL,
    cell: ({ band, rule: r }) => (
      <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <span className="whitespace-nowrap tabular">{channelRanges(band, r)}</span>
        {r.indoor_only && <span className="text-xs whitespace-nowrap text-muted-foreground">indoors only</span>}
        {r.dfs && (
          <span className="inline-flex items-center gap-1 text-xs font-medium whitespace-nowrap text-warning">
            <span aria-hidden="true" className="size-1.5 rounded-full bg-current" />
            radar check
          </span>
        )}
        {r.no_ir && <span className="text-xs whitespace-nowrap text-muted-foreground">can’t start a network</span>}
      </span>
    ),
  },
  {
    label: 'Max power',
    className: cn(CELL, 'whitespace-nowrap tabular'),
    cell: ({ rule: r }) => (
      <>
        {r.eirp} dBm {/* the milliwatts only where there's room: a phone keeps the dBm */}
        <span className="hidden text-muted-foreground @md:inline">({Math.round(10 ** (r.eirp / 10))} mW)</span>
      </>
    ),
  },
  {
    label: 'Max width',
    className: cn(CELL, 'text-right whitespace-nowrap tabular'),
    cell: ({ rule: r }) => `${String(r.max_bw)} MHz`,
  },
];

function Rules({ country, bandsHere }: { country: string; bandsHere: readonly string[] }): ReactElement | null {
  const reg = useLive(wifiQueries.regulatory(country)).data;
  if (country === '' || reg === undefined) return null;
  const groups = bandsHere.flatMap((band) => {
    const b = bands[band];
    if (b === undefined) return [];
    const rules = reg.rules.filter((r) => r.end > b.from && r.start < b.to && channelRanges(band, r) !== '');
    return [
      {
        key: b.label,
        header: <span className="font-medium">{b.label}</span>,
        rows: rules.map((rule) => ({ band, rule })),
        empty: <span className="text-destructive">Not allowed in this country</span>,
      },
    ];
  });
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <DataTable
        label={`What ${country} allows on each band`}
        columns={columns}
        groups={groups}
        rowKey={({ band, rule: r }) => `${band}:${String(r.start)}-${String(r.end)}`}
        empty="No Wi-Fi band here."
        framed={false}
        cards={false}
      />
      <p className="text-xs text-muted-foreground">
        From wireless-regdb, the country rules OpenWrt and Linux use.
        {reg.dfs_region in regionNames ? ` Radar detection follows ${regionNames[reg.dfs_region] ?? ''}.` : ''}
      </p>
    </div>
  );
}

/** The country, for every band at once, and what its rules let Wi-Fi do: first on the page, condensed. */
export function CountryCard({
  countries,
  value,
  saved,
  filled,
  needed,
  mixed,
  radios,
  bandsHere,
  onChange,
}: {
  countries: readonly Country[];
  value: string;
  /** What's set on the router ('' for nothing, or radios with different ones). */
  saved: string;
  /** The other radios' country, filled in for one without; '' for none. */
  filled: string;
  /** A band is being turned on, and that waits for a country. */
  needed: boolean;
  /** Each radio's own country when they differ. */
  mixed: readonly RadioCountry[];
  /** Every radio section: the country is set on each. */
  radios: readonly string[];
  bandsHere: readonly string[];
  onChange: (country: string) => void;
}): ReactElement {
  const options: SearchOption[] = countries.map((c) => ({
    value: c.code,
    label: `${c.name} (${c.code})`,
    ...(aliases[c.code] === undefined ? {} : { keywords: aliases[c.code] }),
  }));
  // set before (LuCI, or an older version of this page) to a country with no rules
  const unregulated = value !== '' && !countries.some((c) => c.code === value);
  if (unregulated) options.unshift({ value, label: `${value} (no Wi-Fi rules)` });
  const unset = saved === '' && value === '' && mixed.length === 0;
  const here = useMemo(() => (unset ? countryHere(countries) : undefined), [unset, countries]);
  return (
    // condensed: the heading, the picker and its hint on the left, what the country allows on the right
    <Card aria-labelledby="wifi-country-title">
      <CardContent>
        <div className="grid items-start gap-x-8 gap-y-4 lg:grid-cols-[minmax(15rem,20rem)_minmax(0,1fr)]">
          <div className="flex flex-col gap-1">
            <CardTitle id="wifi-country-title">Country</CardTitle>
            <Field
              id="wifi-country"
              label="Country the router is in"
              labelHidden
              className="pt-1 pb-0"
              {...explain(
                'Its rules set every band’s channels and power, and following them is up to you. Each country’s law decides which Wi-Fi channels may be used, how much power they may transmit, which are indoors only, and where Wi-Fi must listen for and give way to radar (weather, aviation, military); the wrong country can break those rules and interfere with radar. The limits shown come from wireless-regdb, the list of country rules OpenWrt and Linux use, and may be out of date or incomplete: check them where you are.',
                radios.map((r) => `wireless.${r}.country`),
              )}
            >
              <SearchSelect id="wifi-country" options={options} value={value} onChange={onChange} placeholder="Not set" />
            </Field>
            {unregulated && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                This router has no Wi-Fi rules for {value}, so the radio ignores it and keeps the rules it had. Choose the country
                the router is in.
              </Note>
            )}
            {saved === '' && mixed.length > 0 && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                The bands have different countries (
                {mixed.map((r) => `${bandLabel(r.band)}: ${r.code === '' ? 'not set' : r.code}`).join(', ')}
                ), set outside this page; the router uses one of them for every band. Choose the country the router is in: saving
                sets it on every band.
              </Note>
            )}
            {saved === '' && filled !== '' && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                The country isn’t set on every band yet, and 5 GHz may not start until it is.
                {value === '' ? '' : ` ${value} is filled in: save to use it.`}
              </Note>
            )}
            {unset && (
              <Note tone={needed ? 'destructive' : 'warning'} icon={<TriangleAlertIcon />}>
                {needed
                  ? 'Choose the country the router is in to turn Wi-Fi on.'
                  : 'No country is set yet. It’s needed to turn Wi-Fi on, and 5 GHz may not start without it.'}
              </Note>
            )}
            {here !== undefined && (
              <div className="flex flex-col items-start gap-1.5 pt-1">
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    onChange(here.code);
                  }}
                >
                  <MapPinCheckIcon />
                  It’s in {here.name}
                </Button>
                <p className="text-xs text-muted-foreground">Suggested by this device’s time zone.</p>
              </div>
            )}
          </div>
          <Rules country={value} bandsHere={bandsHere} />
        </div>
      </CardContent>
    </Card>
  );
}
