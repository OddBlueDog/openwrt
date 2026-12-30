import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Adding a list of your own, or changing one: banIP's custom feed fields
// (its web addresses for IPv4 and IPv6, how to read a line, its direction,
// its port limit), checked as banIP checks them, and tried out before it's
// saved: the router fetches the address and counts what the rule finds.
import { FlaskConicalIcon, LoaderCircleIcon, Trash2Icon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { formatBytes, formatNumber } from '@/lib/format';
import { errorMessage } from '@/lib/utils';
import { type Feed, type FeedTest, removeFeed, saveFeed, testFeed } from './api';
import { definitionOf, type FeedForm, feedFormSchema } from './feed-form';
import { useBanipWrite } from './queries';

const EXAMPLE_URL = 'https://example.org/blocklist.txt';

const RULES = [
  {
    value: 'feed 1',
    get label(): string {
      return tx('banip', 'feedSheet.rule.lines');
    },
  },
  {
    value: 'feed 1 ,',
    get label(): string {
      return tx('banip', 'feedSheet.rule.csv');
    },
  },
  {
    value: 'feed 13',
    get label(): string {
      return tx('banip', 'feedSheet.rule.columns');
    },
  },
  {
    value: 'feed 4 "',
    get label(): string {
      return tx('banip', 'feedSheet.rule.json');
    },
  },
  {
    value: 'suricata 1',
    get label(): string {
      return tx('banip', 'feedSheet.rule.suricata');
    },
  },
];

export function FeedSheet({
  feed,
  names,
  onClose,
  onSaved,
}: {
  feed: Feed | undefined;
  names: readonly string[];
  onClose: () => void;
  onSaved: () => void;
}): ReactElement {
  const id = useId();
  const saved = useMemo(
    (): FeedForm => ({
      name: feed?.name ?? '',
      descr: feed?.descr ?? '',
      url_4: feed?.url_4 ?? '',
      url_6: feed?.url_6 ?? '',
      rule: feed?.rule ?? 'feed 1',
      chain: feed?.chain === 'out' || feed?.chain === 'inout' ? feed.chain : 'in',
      flag: feed?.flag ?? '',
    }),
    [feed],
  );
  const schema = useMemo(() => feedFormSchema(names, feed !== undefined), [names, feed]);
  // banIP's reads are asked again once a list is saved or removed
  const write = useBanipWrite();
  const {
    settings,
    values: f,
    failed: saveFailed,
    submitting,
  } = useSheetForm({
    schema,
    saved,
    submit: (v) =>
      write
        .mutateAsync(() => saveFeed(v.name, definitionOf(v)))
        .then(
          () => {
            onSaved();
            return undefined;
          },
          (err: unknown) => errorMessage(err),
        ),
  });
  const { form } = settings;
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState<string>();
  const [failed, setFailed] = useState<string>();
  const [test, setTest] = useState<FeedTest>();
  const errors: Partial<Record<keyof FeedForm, string>> = formErrors(schema, f);
  const show = (k: keyof FeedForm): string | undefined => (tried ? errors[k] : undefined);
  const run = (what: string, fn: () => Promise<unknown>, after?: () => void): void => {
    setBusy(what);
    setFailed(undefined);
    (what === 'test' ? fn() : write.mutateAsync(fn)).then(
      () => {
        setBusy(undefined);
        after?.();
      },
      (err: unknown) => {
        setBusy(undefined);
        setFailed(errorMessage(err));
      },
    );
  };
  const field = (k: keyof FeedForm, label: string, hint: string, input: ReactElement): ReactElement => (
    <div className="grid gap-1.5">
      <label htmlFor={`${id}-${k}`} className="text-sm font-medium">
        {label}
      </label>
      {input}
      {show(k) !== undefined && <p className="text-xs text-destructive">{show(k)}</p>}
      <p className="text-xs text-muted-foreground">{hint}</p>
    </div>
  );
  return (
    <Sheet
      open
      onOpenChange={(o) => {
        if (!o) onClose();
      }}
    >
      <SheetContent aria-describedby={`${id}-desc`}>
        <div className="border-b px-6 py-4">
          <SheetTitle className="pr-8">
            {feed === undefined
              ? tx('banip', 'protection.catalogue.add')
              : tx('banip', 'feedSheet.title.change', { name: feed.name })}
          </SheetTitle>
          <SheetDescription id={`${id}-desc`} className="mt-0.5 text-xs">
            {tx('banip', 'feedSheet.description')}
          </SheetDescription>
        </div>
        <div className="flex flex-1 flex-col gap-5 overflow-y-auto px-6 py-5">
          {field(
            'name',
            tx('banip', 'feedSheet.name.label'),
            tx('banip', 'feedSheet.name.hint'),
            <Input
              id={`${id}-name`}
              value={f.name}
              disabled={feed !== undefined}
              className="font-mono"
              onChange={(e) => {
                form.setFieldValue('name', e.target.value.toLowerCase());
              }}
            />,
          )}
          {field(
            'descr',
            tx('banip', 'feedSheet.descr.label'),
            tx('banip', 'feedSheet.descr.hint'),
            <Input
              id={`${id}-descr`}
              value={f.descr}
              onChange={(e) => {
                form.setFieldValue('descr', e.target.value);
              }}
            />,
          )}
          {field(
            'url_4',
            tx('banip', 'feedSheet.url4.label'),
            tx('banip', 'feedSheet.url4.hint'),
            <Input
              id={`${id}-url_4`}
              value={f.url_4}
              spellCheck={false}
              className="font-mono text-xs"
              placeholder={EXAMPLE_URL}
              onChange={(e) => {
                form.setFieldValue('url_4', e.target.value.trim());
              }}
            />,
          )}
          {field(
            'url_6',
            tx('banip', 'feedSheet.url6.label'),
            tx('banip', 'feedSheet.url6.hint'),
            <Input
              id={`${id}-url_6`}
              value={f.url_6}
              spellCheck={false}
              className="font-mono text-xs"
              onChange={(e) => {
                form.setFieldValue('url_6', e.target.value.trim());
              }}
            />,
          )}
          <div className="grid gap-1.5">
            <label htmlFor={`${id}-rule`} className="text-sm font-medium">
              {tx('banip', 'feedSheet.rule.label')}
            </label>
            <Select
              value={RULES.some((r) => r.value === f.rule) ? f.rule : '__own'}
              onValueChange={(v) => {
                if (v !== '__own') form.setFieldValue('rule', v);
              }}
            >
              <SelectTrigger id={`${id}-rule`}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {RULES.map((r) => (
                  <SelectItem key={r.value} value={r.value}>
                    {r.label}
                  </SelectItem>
                ))}
                <SelectItem value="__own">{tx('banip', 'feedSheet.rule.own')}</SelectItem>
              </SelectContent>
            </Select>
            <Input
              aria-label={tx('banip', 'feedSheet.rule.input')}
              value={f.rule}
              className="font-mono text-xs"
              onChange={(e) => {
                form.setFieldValue('rule', e.target.value);
              }}
            />
            {show('rule') !== undefined && <p className="text-xs text-destructive">{show('rule')}</p>}
            <p className="text-xs text-muted-foreground">{tx('banip', 'feedSheet.rule.hint')}</p>
          </div>
          <div className="grid gap-1.5">
            <label htmlFor={`${id}-chain`} className="text-sm font-medium">
              {tx('banip', 'feedSheet.chain.label')}
            </label>
            <Select
              value={f.chain}
              onValueChange={(v) => {
                form.setFieldValue('chain', v as FeedForm['chain']);
              }}
            >
              <SelectTrigger id={`${id}-chain`}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="in">{tx('banip', 'feedSheet.chain.in')}</SelectItem>
                <SelectItem value="out">{tx('banip', 'feedSheet.chain.out')}</SelectItem>
                <SelectItem value="inout">{tx('banip', 'protection.direction.both')}</SelectItem>
              </SelectContent>
            </Select>
          </div>
          {field(
            'flag',
            tx('banip', 'feedSheet.flag.label'),
            tx('banip', 'feedSheet.flag.hint'),
            <Input
              id={`${id}-flag`}
              value={f.flag}
              className="font-mono text-xs"
              onChange={(e) => {
                form.setFieldValue('flag', e.target.value.replace(/\s+/g, ' ').trimStart());
              }}
            />,
          )}
          <div className="flex flex-col gap-2 rounded-lg border bg-card px-4 py-3">
            <div className="flex items-center justify-between gap-3">
              <p className="text-sm font-medium">{tx('banip', 'feedSheet.test.title')}</p>
              <Button
                size="sm"
                variant="outline"
                disabled={
                  busy !== undefined ||
                  (f.url_4 === '' && f.url_6 === '') ||
                  errors.url_4 !== undefined ||
                  errors.url_6 !== undefined ||
                  errors.rule !== undefined
                }
                onClick={() => {
                  setTest(undefined);
                  run('test', async () => {
                    setTest(await testFeed(f.url_4 !== '' ? f.url_4 : f.url_6, f.rule, f.flag));
                  });
                }}
              >
                <T
                  ns="banip"
                  k="feedSheet.fetchAndCount"
                  values={{ value: busy === 'test' ? <LoaderCircleIcon className="animate-spin" /> : <FlaskConicalIcon /> }}
                />
              </Button>
            </div>
            {test === undefined ? (
              <p className="text-xs text-muted-foreground">{tx('banip', 'feedSheet.test.hint')}</p>
            ) : test.reachable === true ? (
              <p className="text-sm">
                {formatBytes(test.bytes ?? 0)}
                {test.truncated === true ? tx('banip', 'feedSheet.theFirst2MB') : ''}: {formatNumber(test.v4 ?? 0)}{' '}
                {tx('banip', 'feedSheet.iPv4And')} {formatNumber(test.v6 ?? 0)} {tx('banip', 'feedSheet.iPv6Entries')}
                {(test.sample ?? []).length > 0 && (
                  <span className="block font-mono text-xs text-muted-foreground">{(test.sample ?? []).join(', ')}</span>
                )}
                {(test.v4 ?? 0) + (test.v6 ?? 0) === 0 && (
                  <span className="block text-xs text-warning">{tx('banip', 'feedSheet.test.nothing')}</span>
                )}
              </p>
            ) : (
              <p className="text-sm text-destructive">
                <T
                  ns="banip"
                  k="feedSheet.couldntFetchIt"
                  values={{
                    value:
                      test.error !== undefined && test.error !== 'empty'
                        ? `: ${test.error}`
                        : tx('banip', 'feedSheet.nothingCameBack'),
                  }}
                />
              </p>
            )}
          </div>
          {(failed ?? saveFailed) !== undefined && <p className="text-sm text-destructive">{failed ?? saveFailed}</p>}
        </div>
        <div className="flex items-center justify-between gap-3 border-t px-6 py-3">
          {feed !== undefined ? (
            <Button
              variant="ghost"
              className="text-destructive"
              disabled={busy !== undefined}
              onClick={() => {
                run('remove', () => removeFeed(feed.name), onSaved);
              }}
            >
              <Trash2Icon /> {feed.builtin ? tx('banip', 'feedSheet.backToBanip') : tx('banip', 'feedSheet.remove')}
            </Button>
          ) : (
            <span />
          )}
          <div className="flex gap-2">
            <Button variant="ghost" onClick={onClose}>
              {tx('common', 'cancel')}
            </Button>
            <Button
              disabled={busy !== undefined || submitting}
              onClick={() => {
                setTried(true);
                setFailed(undefined);
                if (Object.keys(errors).length === 0) settings.save();
              }}
            >
              {submitting && <LoaderCircleIcon className="animate-spin" />}
              {tx('common', 'save')}
            </Button>
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}
