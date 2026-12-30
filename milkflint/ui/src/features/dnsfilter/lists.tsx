import { formatLocale } from '@/i18n/intl';
import { formatText, hasText, tx } from '@/i18n/core';
// The lists: those turned on from the catalog, with the memory they take,
// each list's last update, and lists of your own, by address or pasted,
// tried before they're kept.
import { ListChecksIcon, LoaderCircleIcon, PlusIcon, ShieldAlertIcon, Trash2Icon, UploadIcon } from 'lucide-react';
import { type ReactElement, useRef, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { EditorSheet } from '@/components/editor-sheet';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { useFormValues } from '@/lib/form/use-settings-form';
import { listText } from '@/lib/format';
import { errorMessage } from '@/lib/utils';
import { type DnsFilterStatus, type ImportChoice, keepList, removeList, type Trial, tryList } from './api';
import {
  type Catalog,
  type CatalogList,
  type DnsFilterForm,
  heldLists,
  knownRules,
  type LastRound,
  lastUpdateText,
  listUpdate,
  listsError,
  listsSentence,
  MB,
  neededKb,
  onFirst,
  type OwnList,
  skipText,
  type Theirs,
  tooLongText,
  unkeepable,
} from './model';
import { useFilterWrite } from './queries';

// Match the shipped list by ID, keeping publisher names and any newer router descriptions intact.
function descriptionOf(list: CatalogList): string {
  const key = `catalog.${list.id}`;
  if (!hasText('dnsfilter', key) || formatText('dnsfilter', key, {}, 'en') !== list.description) return list.description;
  return formatText('dnsfilter', key);
}

const examples = { id: 'my_list', url: 'https://' } as const;

export function Lists({
  form,
  catalog,
  status,
  theirs,
}: {
  form: SettingsFormApi<DnsFilterForm>;
  catalog: Catalog;
  status: DnsFilterStatus | undefined;
  theirs: Theirs;
}): ReactElement {
  const f = useFormValues(form);
  const [adding, setAdding] = useState(false);
  const ids = f.lists;
  const held = heldLists(ids, theirs);
  const need = neededKb(held, f.own, catalog);
  // more than the router uses, your own counted: the form's save is held back for it
  const tooMany = listsError(held, f.own, catalog);
  const free = status === undefined ? undefined : status.memory.available_kb - status.memory.reserve_kb;
  // the lists saved on at the top, so a row doesn't move from under the
  // pointer as its switch is clicked
  const first = catalog.lists.filter((l) => l.on).map((l) => l.id);
  // its last good update's count, else the catalog's
  const sizeOf = (l: CatalogList): number | null => knownRules(l.rules, listUpdate(l, status?.update).result);
  const columns: Column<CatalogList>[] = [
    {
      label: tx('dnsfilter', 'lists.on'),
      cell: (l) => (
        <Switch
          aria-label={tx('dnsfilter', 'lists.use', { name: l.name })}
          checked={ids.includes(l.id)}
          onCheckedChange={(on) => {
            form.setFieldValue('lists', on ? [...f.lists, l.id] : f.lists.filter((x) => x !== l.id));
          }}
        />
      ),
    },
    {
      label: tx('dnsfilter', 'lists.list'),
      cell: (l) => (
        <div>
          <div className="font-medium">
            {l.name} {l.role === 'allow' && <Badge variant="secondary">{tx('dnsfilter', 'lists.letsThrough')}</Badge>}
          </div>
          <div className="text-sm text-muted-foreground">{descriptionOf(l)}</div>
          {!ids.includes(l.id) && theirs.has(l.id) && (
            <div className="text-sm">{tx('dnsfilter', 'lists.onFor', { names: listText(theirs.get(l.id) ?? []) })}</div>
          )}
        </div>
      ),
      sort: (l) => l.name,
    },
    {
      label: tx('dnsfilter', 'lists.size'),
      cell: (l) => {
        const rules = sizeOf(l);
        return rules === null ? (
          <span className="text-muted-foreground">{tx('dnsfilter', 'lists.knownAfterItsFirstUpdate')}</span>
        ) : (
          tx('dnsfilter', 'model.ruleCount', { count: rules })
        );
      },
      sort: (l) => sizeOf(l) ?? undefined,
    },
    {
      label: tx('dnsfilter', 'lists.lastUpdate'),
      cell: (l) => {
        const u = listUpdate(l, status?.update);
        return ids.includes(l.id) || u.result !== null ? lastUpdateText(u.result, l.left_out_since, u.at) : '—';
      },
    },
  ];
  return (
    <Card>
      <CardHeading
        icon={ListChecksIcon}
        title={tx('dnsfilter', 'lists.lists')}
        description={tx('dnsfilter', 'lists.chooseListsYouTrustAnExceptionIn')}
        action={
          <Button
            size="sm"
            variant="outline"
            onClick={() => {
              setAdding(true);
            }}
          >
            <PlusIcon /> {tx('dnsfilter', 'lists.aListOfYourOwn')}
          </Button>
        }
      />
      <CardContent className="flex flex-col gap-3">
        <p className="text-sm">
          {listsSentence(ids, f.own, catalog).map((p) =>
            typeof p === 'string' ? (
              p
            ) : p.home === '' ? (
              p.name
            ) : (
              <a key={p.id} href={p.home} target="_blank" rel="noreferrer noopener" className="link underline-offset-4">
                {p.name}
              </a>
            ),
          )}
        </p>
        <div className="text-sm tabular">
          {tx('dnsfilter', 'lists.needsAbout')} {MB(need.kb)} {tx('dnsfilter', 'lists.whileItUpdates')}
          {free === undefined ? '' : tx('dnsfilter', 'lists.theRouterHasToSpare', { value: MB(Math.max(0, free)) })}.
          {need.unknown > 0 && tx('dnsfilter', 'lists.ofTheseListsHasNoSizeYet', { unknown: String(need.unknown) })}
        </div>
        {tooMany !== undefined && (
          <Alert variant="destructive">
            <ShieldAlertIcon />
            <AlertTitle>{tx('dnsfilter', 'lists.tooManyListsOn')}</AlertTitle>
            <AlertDescription>{tooMany}</AlertDescription>
          </Alert>
        )}
        {free !== undefined && need.kb > free && (
          <Alert variant="warning">
            <ShieldAlertIcon />
            <AlertTitle>{tx('dnsfilter', 'lists.tooMuchForThisRoutersMemoryNow')}</AlertTitle>
            <AlertDescription>{tx('dnsfilter', 'lists.theUpdateWouldBeRefusedTurnSome')}</AlertDescription>
          </Alert>
        )}
        {(['security', 'content'] as const).map((part) => (
          <section key={part} className="flex flex-col gap-1">
            <h3 className="font-medium">{tx('dnsfilter', `lists.part.${part}`)}</h3>
            <p className="text-sm text-muted-foreground">{tx('dnsfilter', `lists.partHint.${part}`)}</p>
            <DataTable
              label={tx('dnsfilter', `lists.part.${part}`)}
              columns={columns}
              rows={onFirst(
                catalog.lists.filter((l) => (l.group === 'security') === (part === 'security')),
                first,
              )}
              defaultOrder={tx('dnsfilter', 'lists.defaultOrderSwitchedOnFirst')}
              rowKey={(l) => l.id}
              empty={tx('dnsfilter', 'lists.emptyTheCatalogCouldn')}
            />
          </section>
        ))}
        {catalog.own.length > 0 && <OwnLists form={form} own={catalog.own} update={status?.update} />}
      </CardContent>
      {adding && (
        <ImportSheet
          onKept={(id) => {
            // kept means turned on: said to a form whose switches of your own
            // were changed and not saved yet, which wouldn't take it from the router
            form.setFieldValue('own', (own) => (own.includes(id) ? own : [...own, id]));
          }}
          onClose={() => {
            setAdding(false);
          }}
        />
      )}
    </Card>
  );
}

/** Your own lists: each one's switch saves with the catalog's, from the save bar; removing one is at once. */
function OwnLists({
  form,
  own,
  update,
}: {
  form: SettingsFormApi<DnsFilterForm>;
  own: OwnList[];
  update: LastRound | null | undefined;
}): ReactElement {
  const f = useFormValues(form);
  const write = useFilterWrite();
  const [failed, setFailed] = useState<string>();
  const columns: Column<OwnList>[] = [
    {
      label: tx('dnsfilter', 'lists.on'),
      cell: (l) => (
        <Switch
          aria-label={tx('dnsfilter', 'lists.use2', { id: l.id })}
          checked={f.own.includes(l.id)}
          onCheckedChange={(on) => {
            form.setFieldValue('own', on ? [...f.own, l.id] : f.own.filter((x) => x !== l.id));
          }}
        />
      ),
    },
    { label: tx('dnsfilter', 'insights.name'), cell: (l) => <span className="font-medium">{l.id}</span>, sort: (l) => l.id },
    {
      label: tx('dnsfilter', 'lists.from'),
      cell: (l) => (l.pasted ? tx('dnsfilter', 'lists.pastedOrUploaded') : l.urls.join(', ')),
    },
    {
      label: tx('dnsfilter', 'lists.kind'),
      cell: (l) => (l.role === 'allow' ? tx('dnsfilter', 'lists.letsThrough') : tx('dnsfilter', 'lists.blocks')),
    },
    {
      label: tx('dnsfilter', 'lists.lastUpdate'),
      cell: (l) => {
        const u = listUpdate(l, update);
        return f.own.includes(l.id) || u.result !== null ? lastUpdateText(u.result, l.left_out_since, u.at) : '—';
      },
    },
    {
      label: tx('dnsfilter', 'lists.remove'),
      hidden: true,
      cell: (l) => (
        <Button
          size="icon"
          variant="ghost"
          aria-label={tx('dnsfilter', 'lists.remove2', { id: l.id })}
          disabled={write.isPending}
          onClick={() => {
            setFailed(undefined);
            write
              .mutateAsync(() => removeList(l.id))
              .then(
                () => {
                  // a switch of it changed and not saved goes with it
                  form.setFieldValue('own', (ids) => (ids.includes(l.id) ? ids.filter((x) => x !== l.id) : ids));
                },
                (err: unknown) => {
                  setFailed(errorMessage(err));
                },
              );
          }}
        >
          <Trash2Icon />
        </Button>
      ),
    },
  ];
  return (
    <>
      <DataTable
        label={tx('dnsfilter', 'lists.yourOwnLists')}
        columns={columns}
        rows={own}
        rowKey={(l) => l.id}
        empty={tx('dnsfilter', 'insights.noneYet')}
      />
      {failed !== undefined && <p className="text-sm text-destructive">{failed}</p>}
    </>
  );
}

/** A list of your own: by its address or its text, tried, then kept. */
function ImportSheet({ onKept, onClose }: { onKept: (id: string) => void; onClose: () => void }): ReactElement {
  const write = useFilterWrite();
  const [how, setHow] = useState<'url' | 'text'>('url');
  const [choice, setChoice] = useState<ImportChoice>({ id: '', role: 'block', plain: 'host', tlds: false });
  const [url, setUrl] = useState('');
  const [text, setText] = useState('');
  const [trial, setTrial] = useState<Trial>();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();
  const file = useRef<HTMLInputElement>(null);
  const source = (): ImportChoice => (how === 'url' ? { ...choice, url } : { ...choice, text });
  // more than the router's web server takes at once: said before it is tried
  const tooLong = how === 'text' ? tooLongText(text, 'list') : undefined;
  const tryIt = (): void => {
    setBusy(true);
    setFailed(undefined);
    tryList(source()).then(
      (t) => {
        setTrial(t);
        setBusy(false);
      },
      (err: unknown) => {
        setFailed(errorMessage(err));
        setBusy(false);
      },
    );
  };
  const keep = (): void => {
    setFailed(undefined);
    const kept = source();
    write
      .mutateAsync(() => keepList(kept))
      .then(
        () => {
          onKept(kept.id);
          onClose();
        },
        (err: unknown) => {
          setFailed(errorMessage(err));
        },
      );
  };
  return (
    <EditorSheet
      title={tx('dnsfilter', 'lists.aListOfYourOwn')}
      description={tx('dnsfilter', 'lists.itsAddressHttpsOnlyOrItsText')}
      onClose={onClose}
      status={failed !== undefined && <span className="text-destructive">{failed}</span>}
      actions={
        <>
          <Button variant="outline" onClick={tryIt} disabled={busy || choice.id === '' || tooLong !== undefined}>
            {busy && <LoaderCircleIcon className="animate-spin" />} {tx('dnsfilter', 'lists.tryIt')}
          </Button>
          <Button onClick={keep} disabled={trial === undefined || unkeepable(trial) !== undefined || write.isPending}>
            {tx('dnsfilter', 'lists.keepIt')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-6 px-6 py-5">
        <div className="divide-y border-t">
          <Field
            id="dnsfilter-own-id"
            label={tx('dnsfilter', 'lists.aShortName')}
            hint={tx('dnsfilter', 'lists.whatThisPageCallsItUpTo')}
          >
            <Input
              id="dnsfilter-own-id"
              value={choice.id}
              placeholder={examples.id}
              onChange={(e) => {
                setChoice({ ...choice, id: e.target.value.toLowerCase() });
                setTrial(undefined);
              }}
            />
          </Field>
          <Field
            id="dnsfilter-own-from"
            label={tx('dnsfilter', 'lists.whereItComesFrom')}
            hint={tx('dnsfilter', 'lists.itsAddressOnTheWebOrIts')}
          >
            <Segmented
              id="dnsfilter-own-from"
              label={tx('dnsfilter', 'lists.whereItComesFrom')}
              value={how}
              options={[
                { value: 'url', label: tx('dnsfilter', 'lists.anAddress') },
                { value: 'text', label: tx('dnsfilter', 'lists.pastedOrAFile') },
              ]}
              onChange={(v) => {
                setHow(v);
                setTrial(undefined);
              }}
            />
          </Field>
          {how === 'url' ? (
            <Field
              id="dnsfilter-own-url"
              label={tx('dnsfilter', 'lists.itsAddress')}
              hint={tx('dnsfilter', 'lists.anAddressCanHoldAKeyThe')}
            >
              <Input
                id="dnsfilter-own-url"
                value={url}
                placeholder={examples.url}
                onChange={(e) => {
                  setUrl(e.target.value);
                  setTrial(undefined);
                }}
              />
            </Field>
          ) : (
            <Field
              id="dnsfilter-own-text"
              label={tx('dnsfilter', 'lists.itsText')}
              hint={tx('dnsfilter', 'lists.pasteTheListHereOrChooseIts')}
              error={tooLong}
            >
              <Textarea
                id="dnsfilter-own-text"
                rows={8}
                value={text}
                aria-invalid={tooLong === undefined ? undefined : true}
                aria-describedby={tooLong === undefined ? undefined : 'dnsfilter-own-text-error'}
                onChange={(e) => {
                  setText(e.target.value);
                  setTrial(undefined);
                }}
              />
              <Button
                variant="outline"
                size="sm"
                className="w-fit"
                onClick={() => {
                  file.current?.click();
                }}
              >
                <UploadIcon /> {tx('dnsfilter', 'lists.chooseAFile')}
              </Button>
              <input
                ref={file}
                type="file"
                accept=".txt,text/plain"
                className="hidden"
                onChange={(e) => {
                  const f = e.target.files?.[0];
                  if (f !== undefined)
                    void f.text().then((t) => {
                      setText(t);
                      setTrial(undefined);
                    });
                  e.target.value = '';
                }}
              />
            </Field>
          )}
          <Field
            id="dnsfilter-own-role"
            label={tx('dnsfilter', 'lists.whatItDoes')}
            hint={tx('dnsfilter', 'lists.blocksTheNamesInItOrLets')}
          >
            <Segmented
              id="dnsfilter-own-role"
              label={tx('dnsfilter', 'lists.whatItDoes')}
              value={choice.role}
              options={[
                { value: 'block', label: tx('dnsfilter', 'lists.blocksNames') },
                { value: 'allow', label: tx('dnsfilter', 'lists.letsNamesThrough') },
              ]}
              onChange={(role) => {
                setChoice({ ...choice, role });
                setTrial(undefined);
              }}
            />
          </Field>
          <Field
            id="dnsfilter-own-plain"
            label={tx('dnsfilter', 'lists.aPlainNameInIt')}
            hint={tx('dnsfilter', 'lists.aLineWithJustANameAs')}
          >
            <Segmented
              id="dnsfilter-own-plain"
              label={tx('dnsfilter', 'lists.aPlainNameInIt')}
              value={choice.plain}
              options={[
                { value: 'host', label: tx('dnsfilter', 'lists.thatNameOnly') },
                { value: 'subtree', label: tx('dnsfilter', 'lists.andEverythingUnderIt') },
              ]}
              onChange={(plain) => {
                setChoice({ ...choice, plain });
                setTrial(undefined);
              }}
            />
          </Field>
        </div>
        {trial !== undefined && <TrialResult trial={trial} />}
      </div>
    </EditorSheet>
  );
}

function TrialResult({ trial }: { trial: Trial }): ReactElement {
  const why = unkeepable(trial);
  if (trial.result === null)
    return (
      <Note tone="destructive" icon={<ShieldAlertIcon />} title={tx('dnsfilter', 'lists.itCouldntBeRead')}>
        {why}
      </Note>
    );
  const r = trial.result;
  const notUnderstood =
    r.not_understood > 0
      ? tx('dnsfilter', 'lists.linesNotUnderstood', {
          value: r.not_understood.toLocaleString(formatLocale()),
          value2: trial.skipped.map((s) => `${String(s.count)} ${skipText(s.reason)}`).join('; '),
        })
      : undefined;
  // nothing usable: it would fail at every update, so it isn't kept
  if (why !== undefined)
    return (
      <Note
        tone="destructive"
        icon={<ShieldAlertIcon />}
        title={tx('dnsfilter', 'lists.noRulesInLines', { value: r.lines.toLocaleString(formatLocale()) })}
      >
        {why}
        {notUnderstood !== undefined && ` ${notUnderstood}`}
      </Note>
    );
  return (
    <Note
      tone="success"
      icon={<ListChecksIcon />}
      title={tx('dnsfilter', 'lists.rulesInLines', {
        value: r.rules.toLocaleString(formatLocale()),
        value2: r.lines.toLocaleString(formatLocale()),
      })}
    >
      {notUnderstood ?? tx('dnsfilter', 'lists.everyLineUnderstood')} {tx('dnsfilter', 'lists.itAddsAbout')} {MB(trial.memory_kb)}{' '}
      {tx('dnsfilter', 'lists.toAnUpdate')}
    </Note>
  );
}
