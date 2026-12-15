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
import { errorMessage } from '@/lib/utils';
import { type DnsFilterStatus, type ImportChoice, keepList, removeList, type Trial, tryList } from './api';
import {
  type Catalog,
  type CatalogList,
  type DnsFilterForm,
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
  tooLongText,
  unkeepable,
} from './model';
import { useFilterWrite } from './queries';

export function Lists({
  form,
  catalog,
  status,
}: {
  form: SettingsFormApi<DnsFilterForm>;
  catalog: Catalog;
  status: DnsFilterStatus | undefined;
}): ReactElement {
  const f = useFormValues(form);
  const [adding, setAdding] = useState(false);
  const ids = f.lists;
  const need = neededKb(ids, f.own, catalog);
  // more than the router uses, your own counted: the form's save is held back for it
  const tooMany = listsError(ids, f.own, catalog);
  const free = status === undefined ? undefined : status.memory.available_kb - status.memory.reserve_kb;
  // the lists saved on at the top, so a row doesn't move from under the
  // pointer as its switch is clicked
  const first = catalog.lists.filter((l) => l.on).map((l) => l.id);
  // its last good update's count, else the catalog's
  const sizeOf = (l: CatalogList): number | null => knownRules(l.rules, listUpdate(l, status?.update).result);
  const columns: Column<CatalogList>[] = [
    {
      label: 'On',
      cell: (l) => (
        <Switch
          aria-label={`Use ${l.name}`}
          checked={ids.includes(l.id)}
          onCheckedChange={(on) => {
            form.setFieldValue('lists', on ? [...f.lists, l.id] : f.lists.filter((x) => x !== l.id));
          }}
        />
      ),
    },
    {
      label: 'List',
      cell: (l) => (
        <div>
          <div className="font-medium">
            {l.name} {l.role === 'allow' && <Badge variant="secondary">Lets through</Badge>}
          </div>
          <div className="text-sm text-muted-foreground">{l.description}</div>
        </div>
      ),
      sort: (l) => l.name,
    },
    {
      label: 'Size',
      cell: (l) => {
        const rules = sizeOf(l);
        return rules === null ? (
          <span className="text-muted-foreground">Known after its first update</span>
        ) : (
          `${rules.toLocaleString('en')} rules`
        );
      },
      sort: (l) => sizeOf(l) ?? undefined,
    },
    {
      label: 'Last update',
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
        title="Lists"
        description="Choose lists you trust. An @@ exception in one list can let a name through when another list blocks it."
        action={
          <Button
            size="sm"
            variant="outline"
            onClick={() => {
              setAdding(true);
            }}
          >
            <PlusIcon /> A list of your own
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
          Needs about {MB(need.kb)} while it updates
          {free === undefined ? '' : `; the router has ${MB(Math.max(0, free))} to spare`}.
          {need.unknown > 0 &&
            ` ${String(need.unknown)} of these lists has no size yet: counted as 100,000 rules until its first update.`}
        </div>
        {tooMany !== undefined && (
          <Alert variant="destructive">
            <ShieldAlertIcon />
            <AlertTitle>Too many lists on</AlertTitle>
            <AlertDescription>{tooMany}</AlertDescription>
          </Alert>
        )}
        {free !== undefined && need.kb > free && (
          <Alert variant="warning">
            <ShieldAlertIcon />
            <AlertTitle>Too much for this router’s memory now</AlertTitle>
            <AlertDescription>The update would be refused. Turn some lists off, the largest first.</AlertDescription>
          </Alert>
        )}
        <DataTable
          label="The catalog"
          columns={columns}
          rows={onFirst(catalog.lists, first)}
          defaultOrder="Switched on first"
          rowKey={(l) => l.id}
          empty="The catalog couldn’t be read."
        />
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
      label: 'On',
      cell: (l) => (
        <Switch
          aria-label={`Use ${l.id}`}
          checked={f.own.includes(l.id)}
          onCheckedChange={(on) => {
            form.setFieldValue('own', on ? [...f.own, l.id] : f.own.filter((x) => x !== l.id));
          }}
        />
      ),
    },
    { label: 'Name', cell: (l) => <span className="font-medium">{l.id}</span>, sort: (l) => l.id },
    { label: 'From', cell: (l) => (l.pasted ? 'Pasted or uploaded' : l.urls.join(', ')) },
    { label: 'Kind', cell: (l) => (l.role === 'allow' ? 'Lets through' : 'Blocks') },
    {
      label: 'Last update',
      cell: (l) => {
        const u = listUpdate(l, update);
        return f.own.includes(l.id) || u.result !== null ? lastUpdateText(u.result, l.left_out_since, u.at) : '—';
      },
    },
    {
      label: 'Remove',
      hidden: true,
      cell: (l) => (
        <Button
          size="icon"
          variant="ghost"
          aria-label={`Remove ${l.id}`}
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
      <DataTable label="Your own lists" columns={columns} rows={own} rowKey={(l) => l.id} empty="None yet." />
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
      title="A list of your own"
      description="Its address (https only) or its text. It is tried first; nothing changes until you keep it."
      onClose={onClose}
      status={failed !== undefined && <span className="text-destructive">{failed}</span>}
      actions={
        <>
          <Button variant="outline" onClick={tryIt} disabled={busy || choice.id === '' || tooLong !== undefined}>
            {busy && <LoaderCircleIcon className="animate-spin" />} Try it
          </Button>
          <Button onClick={keep} disabled={trial === undefined || unkeepable(trial) !== undefined || write.isPending}>
            Keep it
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-6 px-6 py-5">
        <div className="divide-y border-t">
          <Field
            id="dnsfilter-own-id"
            label="A short name"
            hint="What this page calls it: up to 32 lower-case letters, digits and _, as my_list."
          >
            <Input
              id="dnsfilter-own-id"
              value={choice.id}
              placeholder="my_list"
              onChange={(e) => {
                setChoice({ ...choice, id: e.target.value.toLowerCase() });
                setTrial(undefined);
              }}
            />
          </Field>
          <Field
            id="dnsfilter-own-from"
            label="Where it comes from"
            hint="Its address on the web, or its text: pasted, or from a file on this device."
          >
            <Segmented
              id="dnsfilter-own-from"
              label="Where it comes from"
              value={how}
              options={[
                { value: 'url', label: 'An address' },
                { value: 'text', label: 'Pasted or a file' },
              ]}
              onChange={(v) => {
                setHow(v);
                setTrial(undefined);
              }}
            />
          </Field>
          {how === 'url' ? (
            <Field id="dnsfilter-own-url" label="Its address" hint="An address can hold a key: the page shows only its site.">
              <Input
                id="dnsfilter-own-url"
                value={url}
                placeholder="https://"
                onChange={(e) => {
                  setUrl(e.target.value);
                  setTrial(undefined);
                }}
              />
            </Field>
          ) : (
            <Field
              id="dnsfilter-own-text"
              label="Its text"
              hint="Paste the list here, or choose its file (plain text, about 60 KB at most: a bigger list by its address)."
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
                <UploadIcon /> Choose a file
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
            label="What it does"
            hint="Blocks the names in it, or lets them through even when another list blocks them."
          >
            <Segmented
              id="dnsfilter-own-role"
              label="What it does"
              value={choice.role}
              options={[
                { value: 'block', label: 'Blocks names' },
                { value: 'allow', label: 'Lets names through' },
              ]}
              onChange={(role) => {
                setChoice({ ...choice, role });
              }}
            />
          </Field>
          <Field
            id="dnsfilter-own-plain"
            label="A plain name in it"
            hint="A line with just a name, as example.com: that name alone, or every name under it too, as ads.example.com."
          >
            <Segmented
              id="dnsfilter-own-plain"
              label="A plain name in it"
              value={choice.plain}
              options={[
                { value: 'host', label: 'That name only' },
                { value: 'subtree', label: 'And everything under it' },
              ]}
              onChange={(plain) => {
                setChoice({ ...choice, plain });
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
      <Note tone="destructive" icon={<ShieldAlertIcon />} title="It couldn’t be read">
        {why}
      </Note>
    );
  const r = trial.result;
  const notUnderstood =
    r.not_understood > 0
      ? `${r.not_understood.toLocaleString('en')} lines not understood: ${trial.skipped
          .map((s) => `${String(s.count)} ${skipText(s.reason)}`)
          .join('; ')}.`
      : undefined;
  // nothing usable: it would fail at every update, so it isn't kept
  if (why !== undefined)
    return (
      <Note tone="destructive" icon={<ShieldAlertIcon />} title={`No rules in ${r.lines.toLocaleString('en')} lines`}>
        {why}
        {notUnderstood !== undefined && ` ${notUnderstood}`}
      </Note>
    );
  return (
    <Note
      tone="success"
      icon={<ListChecksIcon />}
      title={`${r.rules.toLocaleString('en')} rules in ${r.lines.toLocaleString('en')} lines`}
    >
      {notUnderstood ?? 'Every line understood.'} It adds about {MB(trial.memory_kb)} to an update.
    </Note>
  );
}
