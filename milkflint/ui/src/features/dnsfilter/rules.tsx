// Your own rules (the lists' syntax, read as the filter reads it) and
// "Check a name": what the filter does with a lookup, and why, with "Let it
// through" when a list blocks it.
import { useSuspenseQuery } from '@tanstack/react-query';
import { LoaderCircleIcon, PenLineIcon, SearchIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { errorMessage } from '@/lib/utils';
import { allowName, type Checked, checkName, setRules } from './api';
import { followRules, skipText } from './model';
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
        <p className="text-sm text-muted-foreground">
          One rule a line, written as the lists are: <code>||ads.example.com^</code> blocks that name and everything under it;{' '}
          <code>@@||shop.example.com^</code> lets it through. A name on its own, as <code>ads.example.com</code>, means that name
          only, not the names under it. A rule on a whole top-level name, as <code>com</code>, is refused. Lines starting with{' '}
          <code>!</code> are notes.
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
          <span className="text-sm text-muted-foreground tabular">{check.rules.toLocaleString('en')} rules in use.</span>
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
        <CheckName />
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
      return 'Not on any list: it is looked up as usual.';
  }
};

function CheckName(): ReactElement {
  const write = useFilterWrite();
  const [name, setName] = useState('');
  const [result, setResult] = useState<Checked>();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();
  const run = (): void => {
    setBusy(true);
    setFailed(undefined);
    checkName(name).then(
      (r) => {
        setResult(r);
        setBusy(false);
      },
      (err: unknown) => {
        setFailed(errorMessage(err));
        setBusy(false);
      },
    );
  };
  return (
    <div className="flex flex-col gap-2 border-t pt-3">
      <Label htmlFor="dnsfilter-check">Check a name</Label>
      <div className="flex gap-2">
        <Input
          id="dnsfilter-check"
          value={name}
          placeholder="example.com"
          onChange={(e) => {
            setName(e.target.value);
            setResult(undefined);
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && name !== '') run();
          }}
        />
        <Button variant="outline" onClick={run} disabled={busy || name === ''}>
          {busy ? <LoaderCircleIcon className="animate-spin" /> : <SearchIcon />} Check
        </Button>
      </div>
      {failed !== undefined && <p className="text-sm text-destructive">{failed}</p>}
      {result !== undefined && (
        <Note tone={result.verdict === 'blocked' ? 'warning' : 'info'} icon={<SearchIcon />} title={result.name}>
          {verdictText(result)}{' '}
          {result.verdict === 'blocked' && result.cause !== 'ownrule' && (
            <Button
              size="sm"
              variant="outline"
              disabled={write.isPending}
              onClick={() => {
                write
                  .mutateAsync(() => allowName(result.name))
                  .then(run, (err: unknown) => {
                    setFailed(errorMessage(err));
                  });
              }}
            >
              Let it through
            </Button>
          )}
        </Note>
      )}
    </div>
  );
}
