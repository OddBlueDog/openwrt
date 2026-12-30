import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The banIP page's Lists tab: your allowlist (always let through, ahead of
// every list) and your blocklist (always blocked, both ways), edited as
// banIP's files are: one address, network, MAC address or domain name a
// line, "#" for a comment. Each line is checked as you type (the gutter
// marks it), the blocklist's against your own networks too; a save goes
// into the loaded sets at once as well as the file. The lines MilkFlint and
// banIP keep up themselves are marked.
import {
  DownloadIcon,
  ListChecksIcon,
  LoaderCircleIcon,
  PlusIcon,
  ShieldCheckIcon,
  ShieldXIcon,
  TriangleAlertIcon,
  UploadIcon,
} from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { type ChangeEvent, type ReactElement, useMemo, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { FormSkeleton } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { ApplyState } from '@/hooks/use-apply';
import { formatNumber } from '@/lib/format';
import { cn, errorMessage } from '@/lib/utils';
import { type BanipConfig, listEntry, type ListName, saveList, saveOptions } from './api';
import { banipQueries, useBanipWrite } from './queries';
import { ENTRY_PROBLEMS, formatEntry, insideConflicts, lineOwner, parseEntry, summarize } from './model';
import { effective, ITEMS, type Options, optionChanges } from './options';

const URL_PREFIX = 'https://';

function download(name: string, text: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

const TEXT: Record<ListName, { title: string; description: string; empty: string; icon: typeof ShieldCheckIcon }> = {
  allowlist: {
    get title(): string {
      return tx('banip', 'lists.allowlist.title');
    },
    get description(): string {
      return tx('banip', 'lists.allowlist.description');
    },
    get empty(): string {
      return tx('banip', 'lists.allowlist.empty');
    },
    icon: ShieldCheckIcon,
  },
  blocklist: {
    get title(): string {
      return tx('banip', 'lists.blocklist.title');
    },
    get description(): string {
      return tx('banip', 'lists.blocklist.description');
    },
    get empty(): string {
      return tx('banip', 'lists.blocklist.empty');
    },
    icon: ShieldXIcon,
  },
};

function ListEditor({ list, c }: { list: ListName; c: BanipConfig }): ReactElement {
  const t = TEXT[list];
  const read = useQuery(banipQueries.list(list));
  const saved = read.data?.text;
  const tooBig = read.data?.tooBig === true;
  const loadError = read.data === undefined && read.error !== null ? errorMessage(read.error) : undefined;
  const [text, setText] = useState('');
  // the text as last read: a new read replaces the text only while it hasn't been edited
  const [base, setBase] = useState<string>();
  if (saved !== undefined && saved !== base) {
    if (base === undefined || text === base) setText(saved);
    setBase(saved);
  }
  const write = useBanipWrite<Awaited<ReturnType<typeof saveList>>>();
  const [state, setState] = useState<ApplyState>({ phase: 'idle' });
  const [quick, setQuick] = useState('');
  const [importing, setImporting] = useState<string>();
  const gutter = useRef<HTMLDivElement>(null);
  const file = useRef<HTMLInputElement>(null);
  const lines = useMemo(() => text.replace(/\n$/, '').split('\n'), [text]);
  const entries = useMemo(() => lines.map(parseEntry), [lines]);
  const summary = summarize(entries);
  const counts = [
    summary.addresses > 0 && tx('banip', 'lists.summary.addresses', { count: summary.addresses }),
    summary.networks > 0 && tx('banip', 'lists.summary.networks', { count: summary.networks }),
    summary.devices > 0 && tx('banip', 'lists.summary.devices', { count: summary.devices }),
    summary.names > 0 && tx('banip', 'lists.summary.names', { count: summary.names }),
  ]
    .filter((x) => x !== false)
    .join(', ')
    .replace(/^$/, tx('banip', 'lists.summary.empty'));
  const problems = entries.map((e, i) => ({ e, line: i + 1 })).filter((x) => x.e.kind === 'invalid');
  const conflicts = list === 'blocklist' ? insideConflicts(entries, c.inside ?? []) : [];
  const dirty = saved !== undefined && text !== saved;
  const q = parseEntry(quick.trim());
  const quickOk = ['v4', 'v6', 'mac', 'domain'].includes(q.kind);
  const save = (): void => {
    setState({ phase: 'applying' });
    const body = lines
      .map((l) => l.trimEnd())
      .join('\n')
      .replace(/\n+$/, '');
    const next = body === '' ? '' : `${body}\n`;
    write
      .mutateAsync(() => saveList(list, next))
      .then(
        (r) => {
          setState({
            phase: 'done',
            nothingChanged: false,
            note:
              r.pending === true
                ? tx('banip', 'lists.savedWithBigListsLoadedTheChange', {
                    value: String(r.added ?? 0),
                    value2: String(r.removed ?? 0),
                  })
                : r.applied === true
                  ? tx('banip', 'lists.inEffectNowAddedTakenOutOf', {
                      value: String(r.added ?? 0),
                      value2: String(r.removed ?? 0),
                    })
                  : tx('banip', 'lists.saved.later'),
          });
          // what was saved is the list now (banIP's reads were asked again)
          setText(next);
          setBase(next);
        },
        (err: unknown) => {
          setState({ phase: 'failed', message: errorMessage(err) });
        },
      );
  };
  if (loadError !== undefined) return <p className="text-sm text-destructive">{loadError}</p>;
  if (saved === undefined) return <FormSkeleton />;
  return (
    <Card>
      <CardHeading
        icon={t.icon}
        title={t.title}
        description={t.description}
        action={
          <>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                download(`banip.${list}.txt`, text);
              }}
            >
              <DownloadIcon /> {tx('banip', 'lists.export')}
            </Button>
            {!tooBig && (
              <Button
                size="sm"
                variant="ghost"
                onClick={() => {
                  file.current?.click();
                }}
              >
                <UploadIcon /> {tx('banip', 'lists.import')}
              </Button>
            )}
            <input
              ref={file}
              type="file"
              accept=".txt,text/plain"
              className="hidden"
              onChange={(e: ChangeEvent<HTMLInputElement>) => {
                const f = e.target.files?.[0];
                if (f !== undefined)
                  void f.text().then((x) => {
                    setImporting(x);
                  });
                e.target.value = '';
              }}
            />
          </>
        }
      />
      <CardContent className="flex flex-col gap-3">
        <ApplyStatus state={state} />
        <form
          className="flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (!quickOk) return;
            if (tooBig) {
              setState({ phase: 'applying' });
              write
                .mutateAsync(() => listEntry(list, 'add', quick.trim()))
                .then(
                  () => {
                    setState({ phase: 'done', nothingChanged: false, note: tx('banip', 'lists.added') });
                    setQuick('');
                  },
                  (err: unknown) => {
                    setState({ phase: 'failed', message: errorMessage(err) });
                  },
                );
              return;
            }
            setText((x) => `${x.replace(/\n*$/, '')}${x.trim() === '' ? '' : '\n'}${formatEntry(quick.trim().toLowerCase())}\n`);
            setQuick('');
          }}
        >
          <Input
            aria-label={tx('banip', 'lists.addToList', { list })}
            value={quick}
            placeholder={tx('banip', 'lists.add.placeholder')}
            spellCheck={false}
            className="min-w-0 flex-1 font-mono placeholder:font-sans"
            aria-invalid={quick.trim() !== '' && !quickOk}
            onChange={(e) => {
              setQuick(e.target.value);
            }}
          />
          <Button type="submit" variant="outline" disabled={!quickOk}>
            <PlusIcon /> {tx('banip', 'protection.asns.add')}
          </Button>
        </form>
        {quick.trim() !== '' && !quickOk && (
          <p className="text-xs text-destructive">{ENTRY_PROBLEMS[q.reason ?? 'unknown'] ?? ENTRY_PROBLEMS['unknown']}</p>
        )}
        {tooBig ? (
          <p className="text-sm text-muted-foreground">
            <T ns="banip" k="lists.thisListIsTooBigToEdit" values={{ value: formatNumber(Math.round(saved.length / 1024)) }} />
          </p>
        ) : (
          <div className="flex h-80 overflow-hidden rounded-md border bg-card focus-within:ring-2 focus-within:ring-ring">
            <div
              ref={gutter}
              aria-hidden="true"
              className="w-12 shrink-0 overflow-hidden border-r bg-muted/40 py-2 text-right font-mono text-xs leading-5"
            >
              {entries.map((e, i) => {
                const owner = lineOwner(e.comment);
                const conflict = conflicts.some((x) => x.value === e.value);
                return (
                  <div
                    key={i}
                    className={cn(
                      'pr-2',
                      e.kind === 'invalid' || conflict
                        ? 'bg-destructive/15 text-destructive'
                        : owner !== 'you' && e.kind !== 'comment' && e.kind !== 'blank'
                          ? 'text-muted-foreground/60'
                          : 'text-muted-foreground',
                    )}
                  >
                    {i + 1}
                  </div>
                );
              })}
            </div>
            <textarea
              aria-label={tx('banip', 'lists.listOneEntryALine', { list })}
              value={text}
              spellCheck={false}
              wrap="off"
              className="min-w-0 flex-1 resize-none bg-transparent px-3 py-2 font-mono text-xs leading-5 outline-none"
              placeholder={t.empty}
              onScroll={(e) => {
                if (gutter.current !== null) gutter.current.scrollTop = e.currentTarget.scrollTop;
              }}
              onChange={(e) => {
                setText(e.target.value);
              }}
            />
          </div>
        )}
        <p className="text-xs text-muted-foreground tabular">
          {summary.managed > 0
            ? tx('banip', 'lists.summary.managed', { counts, managed: summary.managed })
            : tx('banip', 'lists.summary', { counts })}
        </p>
        {problems.length > 0 && (
          <ul className="flex flex-col gap-1 text-xs text-destructive">
            {problems.slice(0, 5).map((p) => (
              <li key={p.line}>
                {tx('banip', 'lists.line')} {p.line}:{' '}
                {ENTRY_PROBLEMS[p.e.reason ?? 'unknown'] ?? tx('banip', 'lists.problem.unknown')}
              </li>
            ))}
            {problems.length > 5 && <li>{tx('banip', 'lists.problem.more', { count: problems.length - 5 })}</li>}
          </ul>
        )}
        {conflicts.length > 0 && (
          <p className="flex items-start gap-2 text-xs text-destructive">
            <TriangleAlertIcon className="mt-0.5 size-3.5 shrink-0" />
            {conflicts
              .slice(0, 3)
              .map((x) => tx('banip', 'lists.conflict.item', { value: x.value, iface: x.iface }))
              .join('; ')}
            {tx('banip', 'lists.theRouterWontSaveThat')}
          </p>
        )}
        {dirty && (
          <div className="flex items-center justify-end gap-2 border-t pt-3">
            <p className="mr-auto text-xs text-muted-foreground">
              {problems.length > 0 || conflicts.length > 0 ? tx('banip', 'lists.unsaved.invalid') : tx('banip', 'lists.unsaved')}
            </p>
            <Button
              variant="ghost"
              size="sm"
              disabled={state.phase === 'applying'}
              onClick={() => {
                setText(saved);
                setState({ phase: 'idle' });
              }}
            >
              {tx('common', 'discard')}
            </Button>
            <Button size="sm" disabled={state.phase === 'applying' || problems.length > 0 || conflicts.length > 0} onClick={save}>
              {state.phase === 'applying' && <LoaderCircleIcon className="animate-spin" />}
              {tx('common', 'saveApply')}
            </Button>
          </div>
        )}
      </CardContent>
      <Dialog
        open={importing !== undefined}
        onOpenChange={(o) => {
          if (!o) setImporting(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T ns="banip" k="lists.importIntoList" values={{ list }} />
            </DialogTitle>
            <DialogDescription>
              <T
                ns="banip"
                k="lists.linesAddThemToWhatsThereOr"
                values={{ value: formatNumber((importing ?? '').split('\n').filter((l) => l.trim() !== '').length) }}
              />
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setText(importing ?? '');
                setImporting(undefined);
              }}
            >
              {tx('banip', 'lists.import.replace')}
            </Button>
            <Button
              onClick={() => {
                setText(
                  (x) =>
                    `${x.replace(/\n*$/, '')}${x.trim() === '' ? '' : '\n'}${(importing ?? '').replace(/\r/g, '').replace(/\n*$/, '')}\n`,
                );
                setImporting(undefined);
              }}
            >
              {tx('banip', 'lists.import.add')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}

const URL_RE = new RegExp(ITEMS.url);

function AllowOptions({ c }: { c: BanipConfig }): ReactElement {
  const saved: Options = {
    ban_autoallowlist: c.options?.['ban_autoallowlist'] ?? null,
    ban_autoallowuplink: c.options?.['ban_autoallowuplink'] ?? null,
    ban_allowurl: c.options?.['ban_allowurl'] ?? null,
    ban_allowlistonly: c.options?.['ban_allowlistonly'] ?? null,
    ban_monitorallowed: c.options?.['ban_monitorallowed'] ?? null,
  };
  const [o, setO] = useState<Options>(saved);
  const write = useBanipWrite();
  const [url, setUrl] = useState('');
  const [state, setState] = useState<ApplyState>({ phase: 'idle' });
  const [confirmOnly, setConfirmOnly] = useState(false);
  const changes = optionChanges(saved, o);
  const urls = effective(o, 'ban_allowurl') as readonly string[];
  const only = effective(o, 'ban_allowlistonly') === '1';
  const save = (): void => {
    setState({ phase: 'applying' });
    write
      .mutateAsync(() => saveOptions(changes))
      .then(
        () => {
          setState({
            phase: 'done',
            nothingChanged: false,
            note: c.enabled === true ? tx('banip', 'allow.applied') : undefined,
          });
        },
        (err: unknown) => {
          setState({ phase: 'failed', message: errorMessage(err) });
        },
      );
  };
  return (
    <Card>
      <CardHeading icon={ListChecksIcon} title={tx('banip', 'allow.title')} />
      <CardContent className="flex flex-col gap-2">
        <ApplyStatus state={state} />
        <div className="divide-y">
          <Field id="banip-autoallow" label={tx('banip', 'allow.auto.label')} hint={tx('banip', 'allow.auto.hint')}>
            <Switch
              id="banip-autoallow"
              checked={effective(o, 'ban_autoallowlist') === '1'}
              onCheckedChange={(v) => {
                setO({ ...o, ban_autoallowlist: v ? '1' : '0' });
              }}
            />
          </Field>
          <Field id="banip-uplink" label={tx('banip', 'allow.uplink.label')} hint={tx('banip', 'allow.uplink.hint')}>
            <Select
              value={effective(o, 'ban_autoallowuplink') as string}
              disabled={effective(o, 'ban_autoallowlist') !== '1'}
              onValueChange={(v) => {
                setO({ ...o, ban_autoallowuplink: v });
              }}
            >
              <SelectTrigger id="banip-uplink">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="subnet">{tx('banip', 'allow.uplink.subnet')}</SelectItem>
                <SelectItem value="ip">{tx('banip', 'allow.uplink.ip')}</SelectItem>
                <SelectItem value="disable">{tx('banip', 'allow.uplink.disable')}</SelectItem>
              </SelectContent>
            </Select>
          </Field>
          <Field id="banip-allowurl" label={tx('banip', 'allow.urls.label')} hint={tx('banip', 'allow.urls.hint')}>
            <div className="flex flex-col gap-2">
              {urls.map((u) => (
                <div key={u} className="flex items-center gap-2">
                  <span className="min-w-0 flex-1 truncate font-mono text-xs">{u}</span>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      setO({ ...o, ban_allowurl: urls.filter((x) => x !== u) });
                    }}
                  >
                    {tx('banip', 'feedSheet.remove')}
                  </Button>
                </div>
              ))}
              <form
                className="flex gap-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (URL_RE.test(url) && !urls.includes(url)) setO({ ...o, ban_allowurl: [...urls, url] });
                  setUrl('');
                }}
              >
                <Input
                  id="banip-allowurl"
                  value={url}
                  placeholder={URL_PREFIX}
                  className="font-mono text-xs"
                  aria-invalid={url !== '' && !URL_RE.test(url)}
                  onChange={(e) => {
                    setUrl(e.target.value.trim());
                  }}
                />
                <Button type="submit" variant="outline" disabled={!URL_RE.test(url)}>
                  {tx('banip', 'protection.asns.add')}
                </Button>
              </form>
            </div>
          </Field>
          <Field id="banip-only" label={tx('banip', 'allow.only.label')} hint={tx('banip', 'allow.only.hint')}>
            <Switch
              id="banip-only"
              checked={only}
              onCheckedChange={(v) => {
                if (v) setConfirmOnly(true);
                else setO({ ...o, ban_allowlistonly: '0' });
              }}
            />
          </Field>
          {only && (
            <Field id="banip-monitorallowed" label={tx('banip', 'allow.monitor.label')} hint={tx('banip', 'allow.monitor.hint')}>
              <Switch
                id="banip-monitorallowed"
                checked={effective(o, 'ban_monitorallowed') === '1'}
                onCheckedChange={(v) => {
                  setO({ ...o, ban_monitorallowed: v ? '1' : '0' });
                }}
              />
            </Field>
          )}
        </div>
        {Object.keys(changes).length > 0 && (
          <div className="flex justify-end gap-2 pt-2">
            <Button
              variant="ghost"
              onClick={() => {
                setO(saved);
              }}
            >
              {tx('common', 'discard')}
            </Button>
            <Button disabled={state.phase === 'applying'} onClick={save}>
              {state.phase === 'applying' && <LoaderCircleIcon className="animate-spin" />}
              {tx('common', 'saveApply')}
            </Button>
          </div>
        )}
      </CardContent>
      <Dialog open={confirmOnly} onOpenChange={setConfirmOnly}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{tx('banip', 'allow.only.confirm.title')}</DialogTitle>
            <DialogDescription>{tx('banip', 'allow.only.confirm.description')}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setConfirmOnly(false);
              }}
            >
              {tx('common', 'cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                setO({ ...o, ban_allowlistonly: '1' });
                setConfirmOnly(false);
              }}
            >
              {tx('banip', 'allow.only.label')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}

export function ListsTab({ c }: { c: BanipConfig }): ReactElement {
  return (
    <div className="grid items-start gap-4 xl:grid-cols-2">
      <ListEditor list="allowlist" c={c} />
      <ListEditor list="blocklist" c={c} />
      <div className="xl:col-span-2">
        <AllowOptions c={c} />
      </div>
    </div>
  );
}
