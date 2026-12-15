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
import { dnsFilterQueries, useFilterWrite } from './queries';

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
        title="Your own rules"
        description="Names you block or let through, whatever the lists say. Yours always win."
      />
      <CardContent className="flex flex-col gap-3">
        <p className="text-sm wrap-anywhere text-muted-foreground">
          Write one rule per line. <code>ads.example.com</code> blocks that name alone. <code>*.example.com</code> blocks only
          subdomains. <code>||example.com^</code> blocks both. Start a rule with <code>@@</code> to allow a match. For example,{' '}
          <code>@@||shop.example.com^$dnstype=A</code> lets IPv4 lookups through for that name and its subdomains. Use{' '}
          <code>!</code> for comments. Whole top-level domains such as <code>com</code> are refused.
        </p>
        <Textarea
          aria-label="Your own rules"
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
            {write.isPending && <LoaderCircleIcon className="animate-spin" />} Save your rules
          </Button>
          <span className="text-sm text-muted-foreground tabular">
            {check.rules.toLocaleString('en')} {check.rules === 1 ? 'rule' : 'rules'} in use.
          </span>
          {failed !== undefined && <span className="text-sm text-destructive">{failed}</span>}
        </div>
        {check.problems.length > 0 && (
          <ul className="text-sm text-warning">
            {check.problems.map(([line, why]) => (
              <li key={line}>
                Line {line}: not used ({skipText(why)}).
              </li>
            ))}
          </ul>
        )}
        <CheckName write={write} />
      </CardContent>
    </Card>
  );
}

const verdictText = (c: Checked): string => {
  const lists = c.lists.length > 0 ? ` by ${c.lists.join(', ')}` : '';
  switch (c.verdict) {
    case 'blocked':
      return c.cause === 'ownrule' ? 'Blocked by your own rules.' : `Blocked${lists}.`;
    case 'observed':
      return `It would be blocked${lists}, but the filter is only watching.`;
    case 'allowed':
      return c.cause === 'ownrule' ? 'Let through by your own rules.' : `Let through${lists}.`;
    case 'paused':
      return 'Let through: the filter is paused.';
    case 'special':
      return 'Answered by the router itself (a name the filter never blocks).';
    default:
      return 'No rule matched this lookup.';
  }
};

function CheckName({ write }: { write: ReturnType<typeof useFilterWrite> }): ReactElement {
  const [name, setName] = useState('');
  const [kind, setKind] = useState('A');
  const [checked, setChecked] = useState(false);
  const [failed, setFailed] = useState<string>();
  // Only ask on Check or after a write. Discard the previous question as
  // soon as either field changes, including when its lookup failed.
  const lookup = useQuery({
    ...dnsFilterQueries.check(name, kind),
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
      <div className="grid grid-cols-[1fr_auto] items-end gap-2 sm:grid-cols-[minmax(0,1fr)_auto_auto]">
        <div className="col-span-2 flex min-w-0 flex-col gap-1.5 sm:col-span-1">
          <Label htmlFor="dnsfilter-check">Check a name</Label>
          <Input
            id="dnsfilter-check"
            value={name}
            readOnly={locked}
            placeholder="example.com"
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
          <Label htmlFor="dnsfilter-kind">Record type</Label>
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
                  {code === 1 ? ' (IPv4)' : code === 28 ? ' (IPv6)' : ''}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <Button variant="outline" onClick={run} disabled={locked || name.trim() === ''}>
          {lookup.isFetching ? <LoaderCircleIcon className="animate-spin" /> : <SearchIcon />} Check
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
          {verdictText(result)}{' '}
          {result.verdict === 'blocked' && result.cause !== 'ownrule' && result.name.includes('.') && (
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
                Let it through
              </Button>
              <span className="text-xs">Allows all record types for this name and its subdomains.</span>
            </div>
          )}
        </Note>
      )}
    </div>
  );
}
