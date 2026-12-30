import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Zones (fw4 zone, forwarding and defaults sections) as OpenWrt lays them
// out: one row per zone with the networks it covers, its three policies
// (input: connections to the router; output: from the router; forward:
// between its own networks), masquerading, MSS clamping and the zones it may
// forward to; the defaults for what no zone covers; then NAT rules. A zone or
// the defaults open in a side sheet that shows the section as it will be
// saved. Only what changed is written, so a policy a zone takes from the
// defaults stays unset.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { CheckIcon, ExternalLinkIcon, PlusIcon, ShieldIcon, SquarePenIcon, Trash2Icon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import type { Change, Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { cn } from '@/lib/utils';
import { useWed } from '../tuning/use-wed';
import { WedNotice } from '../tuning/wed-notice';
import type { Counters, FirewallData } from './api';
import type { Actions } from './forms';
import { useOpenedSection } from './use-opened-section';
import { defaultsChanges, defaultsFormOf, defaultsFormSchema, zoneChanges, zoneForm, zoneFormSchema } from './zone-form';
import {
  type FirewallConfig,
  managerOf,
  type Policy,
  SYN_RATE_FW4,
  SYN_RATE_MILKFLINT,
  synRateLabel,
  verdictLabel,
  type Zone,
  zoneTitle,
  zoneUsers,
} from './model';
import { NatTable } from './nat';
import { Segmented, SwitchRow } from './parts';
import { FieldLabel, Opt, UciPreview } from './sheet-parts';
import { OffBadge, OriginMark, RowButton, Verdict, ZoneIcon } from './table-parts';

const MASQ_OPTION = 'masq';
const MTU_OPTION = 'mtu_fix';
const FORWARDING_SECTION = 'forwarding';

const policies: readonly Policy[] = ['ACCEPT', 'REJECT', 'DROP'];

const policyHints: Record<Policy, string> = {
  get ACCEPT(): string {
    return tx('firewall', 'sheet.action.accept');
  },
  get REJECT(): string {
    return tx('firewall', 'zones.policy.reject');
  },
  get DROP(): string {
    return tx('firewall', 'zones.policy.drop');
  },
};

/** A policy as three choices, with what the chosen one does under it. */
function PolicyField({
  label,
  opt,
  hint,
  value,
  onChange,
}: {
  label: string;
  opt: string;
  hint: string;
  value: Policy;
  onChange: (p: Policy) => void;
}): ReactElement {
  return (
    <div className="grid gap-1.5">
      <FieldLabel label={label} opt={opt} />
      <p className="-mt-1 text-xs text-muted-foreground">{hint}</p>
      <Segmented<Policy>
        label={label}
        value={value}
        options={policies.map((value) => ({ value, label: verdictLabel(value) }))}
        onChange={onChange}
      />
      <p className="text-xs text-muted-foreground">{policyHints[value]}</p>
    </div>
  );
}

/** Zone chips to pick from: other zones, each on or off. */
function ZoneChips({
  id,
  zones,
  value,
  onChange,
  label,
}: {
  id: string;
  zones: readonly string[];
  value: readonly string[];
  onChange: (v: string[]) => void;
  label: string;
}): ReactElement {
  if (zones.length === 0) return <p className="text-xs text-muted-foreground">{tx('firewall', 'zones.chips.none')}</p>;
  return (
    <div id={id} className="flex flex-wrap gap-1.5" role="group" aria-label={label}>
      {zones.map((z) => {
        const on = value.includes(z);
        return (
          <button
            key={z}
            type="button"
            aria-pressed={on}
            onClick={() => {
              onChange(on ? value.filter((x) => x !== z) : [...value, z]);
            }}
            className={cn(
              'flex items-center gap-1 rounded-md border px-2 py-1 font-mono text-xs transition-colors',
              on ? 'border-primary/40 bg-primary/10 text-primary' : 'text-muted-foreground hover:bg-accent',
            )}
          >
            {on && <CheckIcon className="size-3" />}
            {z}
          </button>
        );
      })}
    </div>
  );
}

function ZoneSheet({
  zone,
  data,
  onClose,
  onSubmit,
}: {
  zone: Zone | undefined;
  data: FirewallData;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (c: Change[]) => Promise<string | undefined>;
}): ReactElement {
  const id = useId();
  const schema = useMemo(() => zoneFormSchema(zone, data.cfg), [zone, data.cfg]);
  const saved = useMemo(() => zoneForm(zone, data), [zone, data]);
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({ schema, saved, submit: (v) => onSubmit(zoneChanges(v, zone, data)) });
  const { form } = settings;
  const nameError = formErrors(schema, f)['name'];
  const changes = nameError === undefined ? zoneChanges(f, zone, data) : [];
  const { last, gone } = useOpenedSection(zone?.section, data.sections);
  const problem = gone ?? failed;
  const others = data.cfg.zones.filter((z) => z.name !== zone?.name).map((z) => z.name);
  const elsewhere = new Map<string, string>();
  for (const z of data.cfg.zones) if (z.name !== zone?.name) for (const n of z.networks) elsewhere.set(n, z.name);
  const networks = [...new Set([...data.networks.map((n) => n.name), ...f.networks])];
  const internet = f.name === 'wan' || f.networks.includes('wan') || f.networks.includes('wan6');
  const forwardNotes = changes.flatMap((c) => {
    if (c.op === 'add' && c.type === 'forwarding')
      return [tx('firewall', 'zones.adds', { value: String(c.values['src']), value2: String(c.values['dest']) })];
    if (c.op === 'delete') {
      const fw = data.cfg.forwardings.find((x) => x.section === c.section);
      return fw === undefined ? [] : [tx('firewall', 'zones.forwardNote.removes', { src: fw.src, dest: fw.dest })];
    }
    if (c.op === 'unset' && c.options.includes('enabled')) {
      const fw = data.cfg.forwardings.find((x) => x.section === c.section);
      return fw === undefined ? [] : [tx('firewall', 'zones.forwardNote.turnsOn', { src: fw.src, dest: fw.dest })];
    }
    return [];
  });
  const managed = zone === undefined ? undefined : managerOf(zone.section);

  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent aria-describedby={`${id}-desc`}>
        <div className="border-b px-6 py-4">
          <SheetTitle className="pr-8">
            {zone === undefined ? tx('firewall', 'zones.sheet.new') : tx('firewall', 'zones.sheet.title', { name: zone.name })}
          </SheetTitle>
          <SheetDescription id={`${id}-desc`} className="mt-0.5 text-xs">
            {zone === undefined
              ? tx('firewall', 'zones.sheet.newDescription')
              : managed !== undefined
                ? tx('firewall', 'zones.madeByThePage', { value: zoneTitle(zone.name, data.cfg), title: managed.title })
                : zoneTitle(zone.name, data.cfg) === zone.name
                  ? tx('firewall', 'zones.sheet.plain')
                  : tx('firewall', 'zones.networksThatShareTheseRules', { value: zoneTitle(zone.name, data.cfg) })}
          </SheetDescription>
        </div>
        <div className="flex-1 overflow-y-auto">
          <div className="flex flex-col gap-5 px-6 py-5">
            <div className="grid gap-1.5">
              <FieldLabel htmlFor={`${id}-name`} label={tx('firewall', 'sheet.name.label')} opt="name" />
              <Input
                id={`${id}-name`}
                className="font-mono"
                value={f.name}
                placeholder={tx('firewall', 'zones.iot')}
                disabled={zone !== undefined}
                aria-invalid={f.name !== '' && nameError !== undefined}
                onChange={(e) => {
                  form.setFieldValue('name', e.target.value.trim());
                }}
              />
              <p
                className={cn('text-xs', f.name !== '' && nameError !== undefined ? 'text-destructive' : 'text-muted-foreground')}
              >
                {f.name !== '' && nameError !== undefined
                  ? nameError
                  : zone === undefined
                    ? tx('firewall', 'zones.field.nameHint.new')
                    : tx('firewall', 'zones.field.nameHint.existing')}
              </p>
            </div>
            <div className="grid gap-1.5">
              <FieldLabel label={tx('firewall', 'zones.field.networks')} opt="network" />
              <div className="flex flex-wrap gap-1.5" role="group" aria-label={tx('firewall', 'zones.field.networks')}>
                {networks.map((n) => {
                  const on = f.networks.includes(n);
                  const live = data.networks.find((x) => x.name === n);
                  const other = elsewhere.get(n);
                  return (
                    <button
                      key={n}
                      type="button"
                      aria-pressed={on}
                      title={other === undefined ? undefined : tx('firewall', 'zones.alsoInZone', { other })}
                      onClick={() => {
                        form.setFieldValue('networks', on ? f.networks.filter((x) => x !== n) : [...f.networks, n]);
                      }}
                      className={cn(
                        'flex items-center gap-1.5 rounded-md border px-2 py-1 font-mono text-xs transition-colors',
                        on ? 'border-primary/40 bg-primary/10 text-primary' : 'text-muted-foreground hover:bg-accent',
                        on && other !== undefined && 'border-warning/60 bg-warning/10 text-warning',
                      )}
                    >
                      <span
                        className={cn('size-1.5 rounded-full', live?.up === true ? 'bg-success' : 'bg-muted-foreground/40')}
                      />
                      {n}
                      {live?.device !== undefined && <span className="opacity-60">{live.device}</span>}
                    </button>
                  );
                })}
              </div>
              <p className={cn('text-xs', f.networks.some((n) => elsewhere.has(n)) ? 'text-warning' : 'text-muted-foreground')}>
                {f.networks.some((n) => elsewhere.has(n))
                  ? tx('firewall', 'zones.aNetworkBelongsInOneZoneOnly', {
                      value: f.networks
                        .filter((n) => elsewhere.has(n))
                        .map((n) => tx('firewall', 'zones.isAlsoIn', { n, value: elsewhere.get(n) ?? '' }))
                        .join('; '),
                    })
                  : tx('firewall', 'zones.field.networksHint')}
              </p>
            </div>
            <PolicyField
              label={tx('firewall', 'zones.policy.input')}
              opt="input"
              hint={tx('firewall', 'zones.zone.inputHint')}
              value={f.input}
              onChange={(p) => {
                form.setFieldValue('input', p);
              }}
            />
            {internet && f.input === 'ACCEPT' && (
              <Alert variant="destructive">
                <AlertDescription>{tx('firewall', 'zones.zone.inputOpen')}</AlertDescription>
              </Alert>
            )}
            {f.name === 'lan' && f.input !== 'ACCEPT' && (
              <Alert variant="warning">
                <AlertDescription>{tx('firewall', 'zones.zone.lanClosed')}</AlertDescription>
              </Alert>
            )}
            <PolicyField
              label={tx('firewall', 'zones.policy.output')}
              opt="output"
              hint={tx('firewall', 'zones.zone.outputHint')}
              value={f.output}
              onChange={(p) => {
                form.setFieldValue('output', p);
              }}
            />
            <PolicyField
              label={tx('firewall', 'zones.policy.forward')}
              opt="forward"
              hint={tx('firewall', 'zones.zone.forwardHint')}
              value={f.forward}
              onChange={(p) => {
                form.setFieldValue('forward', p);
              }}
            />
            <SwitchRow
              id={`${id}-masq`}
              checked={f.masq}
              onChange={(v) => {
                form.setFieldValue('masq', v);
              }}
              title={
                <span className="flex items-center gap-2">
                  {tx('firewall', 'zones.masq.title')} <Opt>{MASQ_OPTION}</Opt>
                </span>
              }
              hint={tx('firewall', 'zones.masq.hint')}
            />
            <SwitchRow
              id={`${id}-mtu`}
              checked={f.mtuFix}
              onChange={(v) => {
                form.setFieldValue('mtuFix', v);
              }}
              title={
                <span className="flex items-center gap-2">
                  {tx('firewall', 'zones.mss.title')} <Opt>{MTU_OPTION}</Opt>
                </span>
              }
              hint={tx('firewall', 'zones.mss.hint')}
            />
            <div className="flex flex-col gap-3 border-t pt-5">
              <div>
                <h3 className="flex items-center gap-2 text-sm font-semibold">
                  {tx('firewall', 'zones.forwarding.title')} <Opt>{FORWARDING_SECTION}</Opt>
                </h3>
                <p className="text-xs text-muted-foreground">{tx('firewall', 'zones.forwarding.hint')}</p>
              </div>
              <div className="grid gap-1.5">
                <span className="text-sm">{tx('firewall', 'zones.forwarding.to')}</span>
                <ZoneChips
                  id={`${id}-to`}
                  label={tx('firewall', 'zones.forwarding.to')}
                  zones={others}
                  value={f.to}
                  onChange={(v) => {
                    form.setFieldValue('to', v);
                  }}
                />
              </div>
              <div className="grid gap-1.5">
                <span className="text-sm">{tx('firewall', 'zones.forwarding.from')}</span>
                <ZoneChips
                  id={`${id}-from`}
                  label={tx('firewall', 'zones.forwarding.from')}
                  zones={others}
                  value={f.from}
                  onChange={(v) => {
                    form.setFieldValue('from', v);
                  }}
                />
              </div>
            </div>
          </div>
          <div className="border-t px-6 py-5">
            <UciPreview type="zone" original={last} changes={changes} />
            {forwardNotes.length > 0 && (
              <p className="mt-2 text-xs text-muted-foreground">
                <T ns="firewall" k="zones.forwarding2" values={{ value: forwardNotes.join('; ') }} />
              </p>
            )}
          </div>
        </div>
        <div className="flex items-center justify-between gap-3 border-t px-6 py-3">
          {problem !== undefined && <p className="text-xs font-medium text-destructive">{problem}</p>}
          <p className={cn('text-xs text-muted-foreground', problem !== undefined && 'sr-only')}>
            {nameError !== undefined
              ? tx('firewall', 'zones.footer.noName')
              : changes.length === 0
                ? tx('firewall', 'sheet.footer.none')
                : tx('firewall', 'sheet.footer.changes', { count: changes.length })}
          </p>
          <div className="flex gap-2">
            <Button variant="ghost" onClick={onClose}>
              {tx('firewall', 'confirm.cancel')}
            </Button>
            <Button disabled={nameError !== undefined || changes.length === 0 || submitting} onClick={settings.save}>
              {tx('firewall', 'zones.sheet.save')}
            </Button>
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}

function DefaultsSheet({
  data,
  onClose,
  onSubmit,
}: {
  data: FirewallData;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (c: Change[]) => Promise<string | undefined>;
}): ReactElement {
  const id = useId();
  const d = data.cfg.defaults;
  const was = useMemo(() => defaultsFormOf(d), [d]);
  const schema = useMemo(() => defaultsFormSchema(was), [was]);
  const section: Section | undefined = data.sections.find((s) => s['.name'] === d.section);
  // hardware offloading with WED needs both kinds of flow offloading: either one off here turns WED off,
  // which puts back what it had turned off; the firewall's own options stay as this sheet sets them
  const wed = useWed();
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({
    schema,
    saved: was,
    submit: (v) =>
      onSubmit([
        ...(wed.on && (!v.offload || !v.offloadHw) ? wed.offChanges({ keepFirewall: true }) : []),
        ...defaultsChanges(v, was, d, section),
      ]),
  });
  const { form } = settings;
  const rateError = formErrors(schema, f)['synRate'];
  const wedOff = wed.on && (!f.offload || !f.offloadHw);
  const changes = defaultsChanges(f, was, d, section);
  const toggle = (
    key: 'synFlood' | 'dropInvalid' | 'offload' | 'offloadHw',
    label: string,
    opt: string,
    hint: string,
    disabled = false,
  ): ReactElement => (
    <SwitchRow
      id={`${id}-${key}`}
      checked={f[key]}
      disabled={disabled}
      onChange={(v) => {
        form.setFieldValue(key, v);
      }}
      title={
        <span className="flex items-center gap-2">
          {label} <Opt>{opt}</Opt>
        </span>
      }
      hint={hint}
    />
  );

  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent aria-describedby={`${id}-desc`}>
        <div className="border-b px-6 py-4">
          <SheetTitle className="pr-8">{tx('firewall', 'zones.defaults.title')}</SheetTitle>
          <SheetDescription id={`${id}-desc`} className="mt-0.5 text-xs">
            {tx('firewall', 'zones.defaults.description')}
          </SheetDescription>
        </div>
        <div className="flex-1 overflow-y-auto">
          <div className="flex flex-col gap-5 px-6 py-5">
            <PolicyField
              label={tx('firewall', 'zones.policy.forward')}
              opt="forward"
              hint={tx('firewall', 'zones.defaults.forwardHint')}
              value={f.forward}
              onChange={(p) => {
                form.setFieldValue('forward', p);
              }}
            />
            {f.forward === 'ACCEPT' && (
              <Alert variant="destructive">
                <AlertDescription>{tx('firewall', 'zones.defaults.forwardOpen')}</AlertDescription>
              </Alert>
            )}
            <PolicyField
              label={tx('firewall', 'zones.policy.input')}
              opt="input"
              hint={tx('firewall', 'zones.defaults.inputHint')}
              value={f.input}
              onChange={(p) => {
                form.setFieldValue('input', p);
              }}
            />
            <PolicyField
              label={tx('firewall', 'zones.policy.output')}
              opt="output"
              hint={tx('firewall', 'zones.defaults.outputHint')}
              value={f.output}
              onChange={(p) => {
                form.setFieldValue('output', p);
              }}
            />
            {toggle(
              'synFlood',
              tx('firewall', 'zones.defaults.synFlood.title'),
              d.synFloodOption,
              tx('firewall', 'zones.defaults.synFlood.hint'),
            )}
            <div className="grid gap-1.5">
              <FieldLabel htmlFor={`${id}-synrate`} label={tx('firewall', 'zones.defaults.synRate.label')} opt="synflood_rate" />
              <Input
                id={`${id}-synrate`}
                inputMode="numeric"
                className="tabular"
                value={f.synRate}
                placeholder={String(SYN_RATE_FW4)}
                disabled={!f.synFlood}
                aria-invalid={rateError !== undefined}
                onChange={(e) => {
                  form.setFieldValue('synRate', e.target.value.trim());
                }}
              />
              <p className={cn('text-xs', rateError === undefined ? 'text-muted-foreground' : 'text-destructive')}>
                {rateError ??
                  tx('firewall', 'zones.eachDeviceAndEachAddressOnThe', {
                    SYN_RATE_FW4: String(SYN_RATE_FW4),
                    SYN_RATE_MILKFLINT: String(SYN_RATE_MILKFLINT),
                  })}
              </p>
            </div>
            {toggle(
              'dropInvalid',
              tx('firewall', 'zones.defaults.dropInvalid.title'),
              'drop_invalid',
              tx('firewall', 'zones.defaults.dropInvalid.hint'),
            )}
            {toggle(
              'offload',
              tx('firewall', 'zones.defaults.offload.title'),
              'flow_offloading',
              tx('firewall', 'zones.defaults.offload.hint'),
            )}
            {toggle(
              'offloadHw',
              tx('firewall', 'zones.defaults.offloadHw.title'),
              'flow_offloading_hw',
              tx('firewall', 'zones.defaults.offloadHw.trafficHint'),
              !f.offload && !f.offloadHw,
            )}
            {wed.on && (
              <WedNotice title={tx('firewall', 'zones.defaults.wed.title')} turningOff={wedOff}>
                {wedOff ? tx('firewall', 'zones.defaults.wed.off') : tx('firewall', 'zones.defaults.wed.on')}
              </WedNotice>
            )}
            {f.offloadHw && !wed.on && (
              <Alert variant="warning">
                <AlertDescription>
                  <p>
                    {tx('firewall', 'zones.smartQueueCantShapeWhatBypassesThe')}
                    <Link {...pageLink('sqm')} className="underline">
                      {tx('firewall', 'zones.smartQueue')}
                    </Link>
                    ).{' '}
                    <Link {...pageLink('priorities')} className="underline">
                      {tx('firewall', 'zones.trafficPriorities')}
                    </Link>{' '}
                    {tx('firewall', 'zones.stopsMarkingToo')}
                  </p>
                </AlertDescription>
              </Alert>
            )}
          </div>
          <div className="border-t px-6 py-5">
            <UciPreview type="defaults" original={section} changes={changes} />
          </div>
        </div>
        <div className="flex items-center justify-between gap-3 border-t px-6 py-3">
          {failed !== undefined ? (
            <p className="text-xs font-medium text-destructive">{failed}</p>
          ) : (
            <p className="text-xs text-muted-foreground">
              {changes.length === 0 ? tx('firewall', 'sheet.footer.none') : tx('firewall', 'zones.defaults.footer')}
            </p>
          )}
          <div className="flex gap-2">
            <Button variant="ghost" onClick={onClose}>
              {tx('firewall', 'confirm.cancel')}
            </Button>
            <Button disabled={changes.length === 0 || rateError !== undefined || submitting} onClick={settings.save}>
              {tx('firewall', 'zones.defaults.save')}
            </Button>
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}

type Open = { kind: 'zone'; zone: Zone | undefined } | { kind: 'defaults' };

interface ZoneCtx {
  data: FirewallData;
  actions: Actions;
  setOpen: (open: Open) => void;
}

function removeZone({ data: { cfg }, actions }: ZoneCtx, z: Zone): void {
  const users = zoneUsers(cfg, z.name);
  actions.confirm({
    title: tx('firewall', 'zones.delete.title', { name: z.name }),
    body: tx('firewall', 'zones.itsNetworksAreLeftInNoZone', {
      value: users.length === 0 ? '' : tx('firewall', 'zones.theseStillNameItAndTheFirewall', { value: users.join(', ') }),
    }),
    action: tx('firewall', 'zones.delete.action'),
    changes: [
      { op: 'delete', config: 'firewall', section: z.section },
      ...cfg.forwardings
        .filter((f) => f.src === z.name || f.dest === z.name)
        .map((f): Change => ({ op: 'delete', config: 'firewall', section: f.section })),
    ],
  });
}

/** The defaults' notes: SYN flood protection, invalid packets, offloading. */
function defaultsNotes(cfg: FirewallConfig): string[] {
  return [
    cfg.defaults.synFlood
      ? tx('firewall', 'zones.sYNFloodProtection', { value: synRateLabel(cfg.defaults.synRate) })
      : tx('firewall', 'zones.defaults.note.noSynFlood'),
    cfg.defaults.dropInvalid && tx('firewall', 'zones.defaults.note.dropInvalid'),
    cfg.defaults.offloadHw
      ? tx('firewall', 'zones.defaults.note.offloadHw')
      : cfg.defaults.offload && tx('firewall', 'zones.defaults.note.offload'),
  ].filter((x): x is string => typeof x === 'string');
}

/** Keep the same policy names and controls in view on a phone and on a desktop. */
function ZoneRow({ zone, ctx }: { zone?: Zone; ctx: ZoneCtx }): ReactElement {
  const { cfg } = ctx.data;
  const policy = zone ?? cfg.defaults;
  const title = zone === undefined ? tx('firewall', 'zones.defaults.title') : zoneTitle(zone.name, cfg);
  const edit =
    zone === undefined ? tx('firewall', 'zones.defaults.editLabel') : tx('firewall', 'zones.row.edit', { name: zone.name });
  const managed = zone === undefined ? undefined : managerOf(zone.section);
  const destinations =
    zone === undefined ? [] : cfg.forwardings.filter((f) => f.enabled && f.src === zone.name).map((f) => f.dest);
  const notes = zone === undefined ? defaultsNotes(cfg) : [];
  const on = (value: boolean): string => (value ? tx('firewall', 'rules.column.on') : tx('firewall', 'table.off'));
  const decision = (label: string, value: Policy): ReactElement => (
    <div className="flex items-center justify-between gap-2 @xl:flex-col @xl:items-start @xl:gap-1">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="flex">
        <Verdict target={value} off={zone?.enabled === false} />
      </dd>
    </div>
  );
  return (
    <li className="relative grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-start gap-x-3 gap-y-3 px-4 py-4 first:rounded-t-xl last:rounded-b-xl hover:bg-accent/40 @3xl:grid-cols-[minmax(0,2fr)_minmax(0,3fr)_5rem] @3xl:items-center @3xl:px-5">
      <div className="flex min-w-0 items-start gap-2.5">
        <span className="mt-0.5">
          {zone === undefined ? <ShieldIcon className="size-4 text-muted-foreground" /> : <ZoneIcon name={zone.name} />}
        </span>
        <div className="flex min-w-0 flex-col gap-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-sm font-semibold wrap-anywhere">{title}</h3>
            {zone !== undefined && title !== zone.name && (
              <span className="font-mono text-xs wrap-anywhere text-muted-foreground">{zone.name}</span>
            )}
            {zone?.enabled === false && <OffBadge />}
            {managed !== undefined && (
              <span className="relative z-10">
                <OriginMark origin={managed} />
              </span>
            )}
          </div>
          {zone === undefined ? (
            <p className="text-xs text-muted-foreground">{tx('firewall', 'zones.defaults.covers')}</p>
          ) : (
            <dl className="flex flex-wrap gap-x-3 gap-y-1 text-xs">
              <div className="flex min-w-0 flex-wrap gap-x-1.5">
                <dt className="text-muted-foreground">{tx('firewall', 'zones.field.networks')}</dt>
                <dd className="font-mono wrap-anywhere">{zone.networks.length === 0 ? '—' : zone.networks.join(', ')}</dd>
              </div>
              <div className="flex min-w-0 flex-wrap gap-x-1.5">
                <dt className="text-muted-foreground">{tx('firewall', 'zones.column.forwardsTo')}</dt>
                <dd className="font-mono wrap-anywhere">{destinations.length === 0 ? '—' : destinations.join(', ')}</dd>
              </div>
            </dl>
          )}
        </div>
      </div>
      <div className="col-span-full grid min-w-0 gap-2 text-xs @3xl:col-span-1">
        <dl className="grid gap-x-4 gap-y-1.5 @xl:grid-cols-3">
          {decision(tx('firewall', 'zones.dl.input'), policy.input)}
          {decision(tx('firewall', 'zones.dl.output'), policy.output)}
          {decision(
            zone === undefined ? tx('firewall', 'zones.dl.betweenZones') : tx('firewall', 'zones.dl.forward'),
            policy.forward,
          )}
        </dl>
        {zone !== undefined ? (
          <dl className="flex flex-wrap items-center gap-x-4 gap-y-1">
            <div className="flex items-center gap-1.5">
              <dt className="text-muted-foreground">{tx('firewall', 'zones.masq.title')}</dt>
              <dd>{on(zone.masq)}</dd>
            </div>
            <div className="flex items-center gap-1.5">
              <dt className="text-muted-foreground">{tx('firewall', 'zones.mss.title')}</dt>
              <dd>{on(zone.mtuFix)}</dd>
            </div>
          </dl>
        ) : (
          notes.length > 0 && <p className="text-muted-foreground">{notes.join(' · ')}</p>
        )}
      </div>
      <div className="col-start-2 row-start-1 flex items-center justify-end @3xl:col-start-3">
        <Button
          variant="ghost"
          size="icon"
          className="text-muted-foreground after:absolute after:inset-0 hover:text-foreground"
          aria-label={edit}
          title={edit}
          disabled={ctx.actions.applying}
          onClick={() => {
            ctx.setOpen(zone === undefined ? { kind: 'defaults' } : { kind: 'zone', zone });
          }}
        >
          <SquarePenIcon />
        </Button>
        {zone !== undefined && (
          <span className="relative">
            <RowButton
              label={tx('firewall', 'zones.row.delete', { name: zone.name })}
              icon={Trash2Icon}
              disabled={ctx.actions.applying}
              onClick={() => {
                removeZone(ctx, zone);
              }}
            />
          </span>
        )}
      </div>
    </li>
  );
}

export function ZonesTab({
  data,
  counters,
  actions,
  onSubmit,
}: {
  data: FirewallData;
  counters: Counters | undefined;
  actions: Actions;
  /** applies a sheet's changes; the failure's message when that didn't go through */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
}): ReactElement {
  const [open, setOpen] = useState<Open>();
  const { cfg } = data;
  const on = cfg.forwardings.filter((f) => f.enabled);
  const close = (): void => {
    setOpen(undefined);
  };
  // a sheet closes once its save went through, and stays open with the failure when it didn't
  const submit = async (changes: Change[]): Promise<string | undefined> => {
    const failed = await onSubmit(changes);
    if (failed === undefined) setOpen(undefined);
    return failed;
  };
  const ctx: ZoneCtx = { data, actions, setOpen };

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted-foreground">
          {tx('firewall', 'zones.count', { zones: cfg.zones.length, forwardings: on.length })}
        </p>
        <Button
          size="sm"
          disabled={actions.applying}
          onClick={() => {
            setOpen({ kind: 'zone', zone: undefined });
          }}
        >
          <PlusIcon /> {tx('firewall', 'zones.add')}
        </Button>
      </div>
      <ul
        aria-label={tx('firewall', 'tabs.zones')}
        className="@container divide-y rounded-xl border bg-card text-card-foreground shadow-xs"
      >
        {cfg.zones.map((zone) => (
          <ZoneRow key={zone.section} zone={zone} ctx={ctx} />
        ))}
        {cfg.zones.length === 0 && <li className="p-4 text-sm text-muted-foreground">{tx('firewall', 'zones.empty')}</li>}
        <ZoneRow ctx={ctx} />
      </ul>
      <NatTable data={data} counters={counters} actions={actions} />
      {cfg.ipsets + cfg.includes > 0 && (
        <p className="flex flex-wrap items-center gap-1 text-sm text-muted-foreground">
          {cfg.ipsets > 0 && cfg.includes > 0
            ? tx('firewall', 'zones.extra.both', { ipsets: cfg.ipsets, includes: cfg.includes })
            : cfg.includes > 0
              ? tx('firewall', 'zones.extra.includes', { includes: cfg.includes })
              : tx('firewall', 'zones.extra.ipsets', { ipsets: cfg.ipsets })}{' '}
          <a href="/cgi-bin/luci/admin/network/firewall" className="inline-flex items-center gap-1 link underline-offset-4">
            {tx('firewall', 'zones.extra.luci')} <ExternalLinkIcon className="size-3" />
          </a>
        </p>
      )}
      {open?.kind === 'zone' && <ZoneSheet zone={open.zone} data={data} onClose={close} onSubmit={submit} />}
      {open?.kind === 'defaults' && <DefaultsSheet data={data} onClose={close} onSubmit={submit} />}
    </div>
  );
}
