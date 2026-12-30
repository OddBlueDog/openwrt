import { SOURCE_LOCALE } from '@/i18n/locales';
import { collator, formatLocale } from '@/i18n/intl';
import { activeLocale, tx, searchWords } from '@/i18n/core';
import { T } from '@/i18n/react';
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
  get GB(): string {
    return searchWords('wifi', 'country.ukBritainGreatBritainEnglandScotlandWales');
  },
  get US(): string {
    return searchWords('wifi', 'country.usaAmericaUnitedStates');
  },
  get AE(): string {
    return searchWords('wifi', 'country.uaeEmiratesDubai');
  },
  NL: 'holland',
  get KR(): string {
    return searchWords('wifi', 'country.southKorea');
  },
  get CZ(): string {
    return searchWords('wifi', 'country.czechRepublicCzechia');
  },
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
  get ETSI(): string {
    return tx('wifi', 'country.theEuropeanETSIStandardWhichManyCountries');
  },
  get FCC(): string {
    return tx('wifi', 'country.theUSFCCStandardWhichManyCountries');
  },
  get JP(): string {
    return tx('wifi', 'country.japansOwnStandard');
  },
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
    get label(): string {
      return tx('wifi', 'country.rules.channels');
    },
    className: CELL,
    cell: ({ band, rule: r }) => (
      <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <span className="whitespace-nowrap tabular">{channelRanges(band, r)}</span>
        {r.indoor_only && (
          <span className="text-xs whitespace-nowrap text-muted-foreground">{tx('wifi', 'country.rules.indoors')}</span>
        )}
        {r.dfs && (
          <span className="inline-flex items-center gap-1 text-xs font-medium whitespace-nowrap text-warning">
            <span aria-hidden="true" className="size-1.5 rounded-full bg-current" />
            {tx('wifi', 'country.rules.radar')}
          </span>
        )}
        {r.no_ir && (
          <span className="text-xs whitespace-nowrap text-muted-foreground">{tx('wifi', 'country.rules.noStart')}</span>
        )}
      </span>
    ),
  },
  {
    get label(): string {
      return tx('wifi', 'country.rules.power');
    },
    className: cn(CELL, 'whitespace-nowrap tabular'),
    cell: ({ rule: r }) => (
      <>
        {r.eirp} dBm {/* the milliwatts only where there's room: a phone keeps the dBm */}
        <span className="hidden text-muted-foreground @md:inline">
          <T ns="wifi" k="country.mW" values={{ value: Math.round(10 ** (r.eirp / 10)) }} />
        </span>
      </>
    ),
  },
  {
    get label(): string {
      return tx('wifi', 'country.rules.width');
    },
    className: cn(CELL, 'text-right whitespace-nowrap tabular'),
    cell: ({ rule: r }) => `${String(r.max_bw)} MHz`,
  },
];

/** A country's name in the language shown; in English, the name the router gives it. */
function countryNamer(): (c: Country) => string {
  if (activeLocale() === SOURCE_LOCALE) return (c) => c.name;
  let names: Intl.DisplayNames | undefined;
  try {
    names = new Intl.DisplayNames([formatLocale()], { type: 'region' });
  } catch {
    names = undefined;
  }
  return (c) => {
    try {
      const name = names?.of(c.code);
      return name === undefined || name === c.code ? c.name : name;
    } catch {
      return c.name;
    }
  };
}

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
        empty: <span className="text-destructive">{tx('wifi', 'country.rules.notAllowed')}</span>,
      },
    ];
  });
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <DataTable
        label={tx('wifi', 'country.rules.caption', { country })}
        columns={columns}
        groups={groups}
        rowKey={({ band, rule: r }) => `${band}:${String(r.start)}-${String(r.end)}`}
        empty={tx('wifi', 'empty.NoWiFiBandHere')}
        framed={false}
        cards={false}
      />
      <p className="text-xs text-muted-foreground">
        <T
          ns="wifi"
          k="country.fromWirelessRegdbTheCountryRulesOpenWrt"
          values={{
            value:
              reg.dfs_region in regionNames
                ? tx('wifi', 'country.radarDetectionFollows', { value: regionNames[reg.dfs_region] ?? '' })
                : '',
          }}
        />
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
  const english = activeLocale() === SOURCE_LOCALE;
  const nameOf = countryNamer();
  const named = countries.map((c) => ({ c, name: nameOf(c) }));
  // the router lists them by their English names: in another language, by the names shown
  if (!english) named.sort((a, b) => collator().compare(a.name, b.name));
  const options: SearchOption[] = named.map(({ c, name }) => {
    // the English name is searched too, with the aliases
    const keywords = [english ? undefined : c.name, aliases[c.code]].filter((k) => k !== undefined).join(' ');
    return {
      value: c.code,
      label: tx('wifi', 'country.option', { name, code: c.code }),
      ...(keywords === '' ? {} : { keywords }),
    };
  });
  // set before (LuCI, or an older version of this page) to a country with no rules
  const unregulated = value !== '' && !countries.some((c) => c.code === value);
  if (unregulated) options.unshift({ value, label: tx('wifi', 'country.noWiFiRules', { value }) });
  const unset = saved === '' && value === '' && mixed.length === 0;
  const here = useMemo(() => (unset ? countryHere(countries) : undefined), [unset, countries]);
  return (
    // condensed: the heading, the picker and its hint on the left, what the country allows on the right
    <Card aria-labelledby="wifi-country-title">
      <CardContent>
        <div className="grid items-start gap-x-8 gap-y-4 lg:grid-cols-[minmax(15rem,20rem)_minmax(0,1fr)]">
          <div className="flex flex-col gap-1">
            <CardTitle id="wifi-country-title">{tx('wifi', 'country.title')}</CardTitle>
            <Field
              id="wifi-country"
              label={tx('wifi', 'country.label')}
              labelHidden
              className="pt-1 pb-0"
              {...explain(
                tx('wifi', 'country.hint'),
                radios.map((r) => `wireless.${r}.country`),
              )}
            >
              <SearchSelect
                id="wifi-country"
                options={options}
                value={value}
                onChange={onChange}
                placeholder={tx('wifi', 'country.placeholder')}
              />
            </Field>
            {unregulated && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                <T ns="wifi" k="country.thisRouterHasNoWiFiRules" values={{ value }} />
              </Note>
            )}
            {saved === '' && mixed.length > 0 && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                <T
                  ns="wifi"
                  k="country.theBandsHaveDifferentCountriesSetOutside"
                  values={{
                    value: mixed
                      .map((r) => `${bandLabel(r.band)}: ${r.code === '' ? tx('wifi', 'country.notSet') : r.code}`)
                      .join(', '),
                  }}
                />
              </Note>
            )}
            {saved === '' && filled !== '' && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                <T
                  ns="wifi"
                  k="country.theCountryIsntSetOnEveryBand"
                  values={{ value: value === '' ? '' : tx('wifi', 'country.isFilledInSaveToUseIt', { value }) }}
                />
              </Note>
            )}
            {unset && (
              <Note tone={needed ? 'destructive' : 'warning'} icon={<TriangleAlertIcon />}>
                {needed ? tx('wifi', 'country.chooseTheCountryTheRouterIsIn') : tx('wifi', 'country.noCountryIsSetYetItsNeeded')}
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
                  {tx('wifi', 'country.itsIn')} {nameOf(here)}
                </Button>
                <p className="text-xs text-muted-foreground">{tx('wifi', 'country.suggestedByThisDevicesTimeZone')}</p>
              </div>
            )}
          </div>
          <Rules country={value} bandsHere={bandsHere} />
        </div>
      </CardContent>
    </Card>
  );
}
