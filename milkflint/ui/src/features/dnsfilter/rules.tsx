import { formatLocale, carryOn } from '@/i18n/intl';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Your own rules (the lists' syntax, read as the filter reads it) and
// "Check a name": what the filter does with a lookup, and why, with "Let it
// through" when a list blocks it.
import { useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { LoaderCircleIcon, PenLineIcon, SearchIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Textarea } from '@/components/ui/textarea';
import { errorMessage } from '@/lib/utils';
import { allowName, type Checked, setRules } from './api';
import { CHECK_TYPES, followRules, skipText } from './model';
import { useAppName } from '../device-control/queries';
import { dnsFilterQueries, useFilterWrite, useHousehold } from './queries';
import { ungrouped } from './who';

/** Checked as a device with no choice of its own. */
const EVERYONE = 'everyone';

const examples = {
  host: 'ads.example.com',
  subdomains: '*.example.com',
  domain: '||example.com^',
  except: '@@||shop.example.com^$dnstype=A',
  tld: 'com',
  test: 'example.com',
} as const;

export function Rules(): ReactElement {
  const { data } = useSuspenseQuery(dnsFilterQueries.rules());
  const write = useFilterWrite();
  const [text, setText] = useState(data.text);
  // the router's text the box last took: a new one (a name let through, a
  // save) is followed, or added to the edits when there are some
  const [base, setBase] = useState(data.text);
  if (data.text !== base) {
    setBase(data.text);
    setText(followRules(text, base, data.text));
  }
  // what the router makes of the rules it has, read again after every save
  const check = data.check;
  const [failed, setFailed] = useState<string>();
  return (
    <Card>
      <CardHeading
        icon={PenLineIcon}
        title={tx('dnsfilter', 'rules.yourOwnRules')}
        description={tx('dnsfilter', 'rules.namesYouBlockOrLetThroughWhatever')}
      />
      <CardContent className="flex flex-col gap-3">
        <p className="text-sm wrap-anywhere text-muted-foreground">
          {tx('dnsfilter', 'rules.writeOneRulePerLine')} <code>{examples.host}</code>{' '}
          {tx('dnsfilter', 'rules.blocksThatNameAlone')} <code>{examples.subdomains}</code>{' '}
          {tx('dnsfilter', 'rules.blocksOnlySubdomains')} <code>{examples.domain}</code>{' '}
          {tx('dnsfilter', 'rules.blocksBothStartARuleWith')} <code>@@</code>
          {carryOn(tx('dnsfilter', 'rules.toAllowAMatchForExample'))} <code>{examples.except}</code>{' '}
          {tx('dnsfilter', 'rules.letsIPv4LookupsThroughForThatName')} <code>!</code>{' '}
          {tx('dnsfilter', 'rules.forCommentsWholeTopLevelDomainsSuch')} <code>{examples.tld}</code>
          {carryOn(tx('dnsfilter', 'rules.areRefused'))}
        </p>
        <Textarea
          aria-label={tx('dnsfilter', 'rules.yourOwnRules')}
          rows={8}
          className="font-mono"
          value={text}
          onChange={(e) => {
            setText(e.target.value);
          }}
        />
        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="sm"
            disabled={write.isPending || text === data.text}
            onClick={() => {
              setFailed(undefined);
              write
                .mutateAsync(() => setRules(text))
                .catch((err: unknown) => {
                  setFailed(errorMessage(err));
                });
            }}
          >
            {write.isPending && <LoaderCircleIcon className="animate-spin" />} {tx('dnsfilter', 'rules.saveYourRules')}
          </Button>
          <span className="text-sm text-muted-foreground tabular">
            <T
              ns="dnsfilter"
              k="rules.inUse"
              values={{
                value: check.rules.toLocaleString(formatLocale()),
                value2: tx('dnsfilter', 'rules.ruleWord', { count: check.rules }),
              }}
            />
          </span>
          {failed !== undefined && <span className="text-sm text-destructive">{failed}</span>}
        </div>
        {check.problems.length > 0 && (
          <ul className="text-sm text-warning">
            {check.problems.map(([line, why]) => (
              <li key={line}>
                <T ns="dnsfilter" k="rules.lineNotUsed" values={{ line, value: skipText(why) }} />
              </li>
            ))}
          </ul>
        )}
        <CheckName write={write} />
      </CardContent>
    </Card>
  );
}

const verdictText = (c: Checked, appName: (id: string) => string): string => {
  if (c.cause === 'app' && c.verdict === 'blocked')
    return tx('dnsfilter', 'rules.blockedApp', { apps: (c.apps ?? []).map(appName).join(', ') });
  const lists = c.lists.length > 0 ? tx('dnsfilter', 'rules.byLists', { lists: c.lists.join(', ') }) : '';
  switch (c.verdict) {
    case 'blocked':
      return c.cause === 'ownrule' ? tx('dnsfilter', 'rules.blockedByYourOwnRules') : tx('dnsfilter', 'rules.blocked', { lists });
    case 'observed':
      return tx('dnsfilter', 'rules.itWouldBeBlockedButTheFilter', { lists });
    case 'allowed':
      return c.cause === 'ownrule'
        ? tx('dnsfilter', 'rules.letThroughByYourOwnRules')
        : tx('dnsfilter', 'rules.letThrough', { lists });
    case 'paused':
      return tx('dnsfilter', 'rules.letThroughTheFilterIsPaused');
    case 'rewritten':
      return tx('dnsfilter', 'rules.answeredWith', { name: c.instead ?? '' });
    case 'special':
      return tx('dnsfilter', 'rules.answeredByTheRouterItselfAName');
    default:
      return tx('dnsfilter', 'rules.noRuleMatchedThisLookup');
  }
};

function CheckName({ write }: { write: ReturnType<typeof useFilterWrite> }): ReactElement {
  const [name, setName] = useState('');
  const appName = useAppName();
  const [kind, setKind] = useState('A');
  const { household, who } = useHousehold();
  const [as, setAs] = useState(EVERYONE);
  const devices = ungrouped(who, household.devices);
  const [checked, setChecked] = useState(false);
  const [failed, setFailed] = useState<string>();
  // Only ask on Check or after a write. Discard the previous question as
  // soon as either field changes, including when its lookup failed.
  const lookup = useQuery({
    ...dnsFilterQueries.check(name, kind, as === EVERYONE ? undefined : as),
    enabled: checked,
    gcTime: 0,
  });
  const locked = lookup.isFetching || write.isPending;
  const result = checked && !lookup.isFetching && !lookup.isError ? lookup.data : undefined;
  const error = checked && lookup.isError ? errorMessage(lookup.error) : failed;
  const run = (): void => {
    if (locked || name.trim() === '') return;
    setFailed(undefined);
    if (checked) void lookup.refetch();
    else setChecked(true);
  };
  return (
    <div className="flex flex-col gap-2 border-t pt-3">
      <div className="flex flex-col gap-1.5">
        <Label htmlFor="dnsfilter-as">{tx('dnsfilter', 'rules.checkAs')}</Label>
        <Select
          value={as}
          disabled={locked}
          onValueChange={(next) => {
            setAs(next);
            setChecked(false);
            setFailed(undefined);
          }}
        >
          <SelectTrigger id="dnsfilter-as" className="sm:w-72">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={EVERYONE}>{tx('dnsfilter', 'rules.anyDevice')}</SelectItem>
            {who.map((w) => (
              <SelectItem key={w.id} value={w.id}>
                {w.name}
              </SelectItem>
            ))}
            {devices.map((d) => (
              <SelectItem key={d.mac} value={d.mac}>
                {d.name ?? d.mac}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
      <div className="grid grid-cols-[1fr_auto] items-end gap-2 sm:grid-cols-[minmax(0,1fr)_auto_auto]">
        <div className="col-span-2 flex min-w-0 flex-col gap-1.5 sm:col-span-1">
          <Label htmlFor="dnsfilter-check">{tx('dnsfilter', 'rules.checkAName')}</Label>
          <Input
            id="dnsfilter-check"
            value={name}
            readOnly={locked}
            placeholder={examples.test}
            onChange={(e) => {
              setName(e.target.value);
              setFailed(undefined);
              setChecked(false);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                run();
              }
            }}
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="dnsfilter-kind">{tx('dnsfilter', 'rules.recordType')}</Label>
          <Select
            value={kind}
            disabled={locked}
            onValueChange={(next) => {
              setKind(next);
              setChecked(false);
              setFailed(undefined);
            }}
          >
            <SelectTrigger id="dnsfilter-kind" className="sm:w-36">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {CHECK_TYPES.map(([code, type]) => (
                <SelectItem key={code} value={type}>
                  {type}
                  {code === 1 ? tx('dnsfilter', 'rules.iPv4') : code === 28 ? tx('dnsfilter', 'rules.iPv6') : ''}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <Button variant="outline" onClick={run} disabled={locked || name.trim() === ''}>
          <T
            ns="dnsfilter"
            k="rules.check"
            values={{ value: lookup.isFetching ? <LoaderCircleIcon className="animate-spin" /> : <SearchIcon /> }}
          />
        </Button>
      </div>
      {error !== undefined && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      {result !== undefined && (
        <Note
          className="wrap-anywhere"
          tone={result.verdict === 'blocked' ? 'warning' : 'info'}
          icon={<SearchIcon />}
          title={`${result.name} · ${kind}`}
        >
          {verdictText(result, appName)}{' '}
          {result.verdict === 'blocked' && result.cause !== 'ownrule' && result.cause !== 'app' && result.name.includes('.') && (
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <Button
                size="sm"
                variant="outline"
                disabled={write.isPending}
                onClick={() => {
                  setFailed(undefined);
                  write
                    .mutateAsync(() => allowName(result.name))
                    .catch((err: unknown) => {
                      setFailed(errorMessage(err));
                    });
                }}
              >
                {tx('dnsfilter', 'rules.letItThrough')}
              </Button>
              <span className="text-xs">{tx('dnsfilter', 'rules.allowsAllRecordTypesForThisName')}</span>
            </div>
          )}
        </Note>
      )}
    </div>
  );
}
