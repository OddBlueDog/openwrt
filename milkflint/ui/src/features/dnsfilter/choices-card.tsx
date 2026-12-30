// Who is filtered how: each home network's choice, edited here, and the
// Device control groups and devices with their own, edited there.
import { Link } from '@tanstack/react-router';
import { PencilIcon, UsersIcon } from 'lucide-react';
import { type ReactElement, useId, useState } from 'react';
import { z } from 'zod';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { EditorSheet } from '@/components/editor-sheet';
import { SearchSelect } from '@/components/search-select';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Label } from '@/components/ui/label';
import { useApply } from '@/hooks/use-apply';
import { tx, useT } from '@/i18n';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { listText } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { BlocksEditor } from '../device-control/app-fields';
import { type AppBlock, parseBlocks, roomError } from '../device-control/limits-model';
import { appBlockSchema } from '../device-control/sheet-form';
import { type Choice, choiceOf, chosen, FILTERINGS, filteringWords, NO_CHOICE, parseNetworkChoices, YOUTUBE } from './choice';
import { ChoiceFields } from './choice-fields';
import { type Household, networkChanges, networkName, networkTarget, skipAdsChanges, ungrouped, type Who } from './who';

const networkSchema = z.object({
  filtering: z.enum(FILTERINGS),
  lists: z.array(z.string()),
  safeSearch: z.boolean(),
  youtube: z.enum(YOUTUBE),
  blocks: z.array(appBlockSchema),
});
type NetworkForm = z.infer<typeof networkSchema>;

export function ChoicesCard({
  household,
  milkflint,
  who,
}: {
  household: Household;
  milkflint: readonly Section[];
  who: readonly Who[];
}): ReactElement {
  const t = useT('dnsfilter');
  const { state, apply } = useApply();
  const [editing, setEditing] = useState<string>();
  const saved = parseNetworkChoices(milkflint);
  const choiceFor = (network: string): Choice => saved.find((n) => n.network === network) ?? NO_CHOICE;
  const free = ungrouped(who, household.devices);
  const { firewall } = household;
  const nameOf = (network: string): string => networkName(network, milkflint);
  // SafeSearch is no filtering, so it's said here beside those words
  const summary = (c: Choice, target: string): string => {
    const words = [...(c.safeSearch ? [t('choice.safeSearch')] : []), ...(chosen(c) ? filteringWords(c) : [])];
    if (parseBlocks(milkflint, target).length > 0) words.push(t('choice.appsBlocked'));
    return words.length > 0 ? listText(words) : t('choice.mode.everyone');
  };
  // the networks, each with its choice, and the groups and devices that have one
  const rows = [
    ...household.networks.map((network) => ({
      key: network,
      name: nameOf(network),
      choice: choiceFor(network),
      target: networkTarget(network, milkflint),
      edit: (
        <Button
          size="icon"
          variant="ghost"
          aria-label={t('who.edit', { name: nameOf(network) })}
          onClick={() => {
            setEditing(network);
          }}
        >
          <PencilIcon />
        </Button>
      ),
    })),
    ...who
      .filter((w) => w.macs.length > 0 && (chosen(w.choice) || parseBlocks(milkflint, w.id).length > 0))
      .map((w) => ({
        key: w.id,
        name: w.name,
        choice: w.choice,
        target: w.id,
        edit: (
          <Button size="icon" variant="ghost" asChild>
            <Link {...pageLink('device-control', w.id)} aria-label={t('who.edit', { name: w.name })}>
              <PencilIcon />
            </Link>
          </Button>
        ),
      })),
  ];
  return (
    <Card>
      <CardHeading icon={UsersIcon} title={t('who.title')} description={t('who.description')} />
      <CardContent className="flex flex-col gap-3">
        <ApplyStatus state={state} />
        {firewall !== undefined && free.length > 0 && roomError(milkflint, '', true) === undefined && (
          <SkipAds
            devices={free}
            submit={(mac) => void apply(skipAdsChanges(mac, firewall, household.devices, milkflint))}
            busy={state.phase === 'applying'}
          />
        )}
        <ul className="divide-y">
          {rows.map((row) => (
            <li key={row.key} className="flex items-center justify-between gap-3 py-2">
              <div className="min-w-0">
                <div className="truncate text-sm font-medium">{row.name}</div>
                <div className="text-sm text-muted-foreground">{summary(row.choice, row.target)}</div>
              </div>
              {row.edit}
            </li>
          ))}
        </ul>
        <p className="text-sm">
          <Link {...pageLink('device-control')} className="link underline-offset-4">
            {t('who.forDevices')}
          </Link>
        </p>
      </CardContent>
      {editing !== undefined && (
        <NetworkSheet
          name={nameOf(editing)}
          saved={{ ...choiceOf(choiceFor(editing)), blocks: parseBlocks(milkflint, networkTarget(editing, milkflint)) }}
          roomFor={(wants) => roomError(milkflint, networkTarget(editing, milkflint), wants)}
          onClose={() => {
            setEditing(undefined);
          }}
          submit={async ({ blocks, ...choice }) => {
            const outcome = await apply(networkChanges(editing, choice, milkflint, blocks));
            if (outcome.phase === 'failed') return outcome.message;
            setEditing(undefined);
            return undefined;
          }}
        />
      )}
    </Card>
  );
}

/** One choice most want, without opening Device control. */
function SkipAds({
  devices,
  submit,
  busy,
}: {
  devices: Household['devices'];
  submit: (mac: string) => void;
  busy: boolean;
}): ReactElement {
  const t = useT('dnsfilter');
  const id = useId();
  const [mac, setMac] = useState('');
  // gone from the list once it has its choice
  const picked = devices.some((d) => d.mac === mac) ? mac : '';
  return (
    <div className="grid gap-2">
      <Label htmlFor={id}>{t('who.skipAds')}</Label>
      <div className="flex flex-wrap items-center gap-2">
        <div className="min-w-48 flex-1">
          <SearchSelect
            id={id}
            options={devices.map((d) => ({ value: d.mac, label: d.name ?? d.mac, keywords: d.mac }))}
            value={picked}
            onChange={setMac}
            placeholder={tx('firewall', 'device.choose')}
          />
        </div>
        <Button
          variant="secondary"
          disabled={picked === '' || busy}
          onClick={() => {
            submit(picked);
          }}
        >
          {t('who.skipAdsAction')}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">{t('who.skipAdsHint')}</p>
    </div>
  );
}

function NetworkSheet({
  name,
  saved,
  roomFor,
  onClose,
  submit,
}: {
  name: string;
  saved: NetworkForm;
  /** why it can't have settings of its own, if it wants them */
  roomFor: (wants: boolean) => string | undefined;
  onClose: () => void;
  submit: (values: NetworkForm) => Promise<string | undefined>;
}): ReactElement {
  const t = useT('dnsfilter');
  const id = useId();
  const { settings, values, failed, submitting } = useSheetForm<NetworkForm>({ schema: networkSchema, saved, submit });
  const { form } = settings;
  const room = roomFor(chosen(values) || values.blocks.length > 0);
  const blocked = Object.values(formErrors(networkSchema, values))[0] ?? room;
  return (
    <EditorSheet
      title={name}
      description={t('who.sheetDescription')}
      onClose={onClose}
      status={failed !== undefined && <span className="text-destructive">{failed}</span>}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={submitting || blocked !== undefined} onClick={settings.save}>
            {tx('common', 'save')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-6 px-6 py-5">
        <ChoiceFields
          id={id}
          value={values}
          onChange={(next) => {
            form.setFieldValue('filtering', next.filtering);
            form.setFieldValue('lists', next.lists);
            form.setFieldValue('safeSearch', next.safeSearch);
            form.setFieldValue('youtube', next.youtube);
          }}
          safeHint={t('who.safeHint')}
        />
        <div className="grid gap-3">
          <span className="text-sm font-medium">{tx('device-control', 'apps.title')}</span>
          <BlocksEditor
            blocks={values.blocks}
            onChange={(blocks: AppBlock[]) => {
              form.setFieldValue('blocks', blocks);
            }}
          />
        </div>
        {room !== undefined && <p className="text-sm font-medium text-destructive">{room}</p>}
      </div>
    </EditorSheet>
  );
}
