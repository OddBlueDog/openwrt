import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Smart Queue's advanced settings, in a sheet from the page's header: what
// sqm-scripts and CAKE take for the internet port's queue, as LuCI has
// them, by direction, with what CAKE will get and the file as it will be.
// The expert choices the page used to show (multi-queue, the upload's ACK
// filter and memory limit) are here too, and settings of sch_cake's and ifb's
// own (./cake-extras.ts), with what they have now. It
// saves on its own, and only what changed (./advanced.ts).
import { Link } from '@tanstack/react-router';
import { pageLink } from '@/lib/router';
import { ArrowDownIcon, ArrowUpIcon, CableIcon, ListIcon, type LucideIcon } from 'lucide-react';
import { evaluate, useSelector } from '@tanstack/react-form';
import { type ReactElement, type ReactNode, useId, useMemo, useState } from 'react';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { Switch } from '@/components/ui/switch';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import type { Change } from '@/lib/api/uci';
import { formatBitrate } from '@/lib/format';
import { useLive } from '@/lib/query/use-live';
import { cn } from '@/lib/utils';
import { tuningQueries } from '../tuning/queries';
import { Opt, UciPreview } from '../firewall/sheet-parts';
import {
  type AdvancedData,
  type AdvancedErrors,
  type AdvancedForm,
  advancedChanges,
  cakeCommand,
  cakeEffect,
  type Direction,
  type DirectionForm,
  downloadMq,
  fillLinkPreset,
  RTT_PRESETS,
  scriptTins,
  advancedFieldNames,
  advancedFormSchema,
} from './advanced';
import {
  CAKE_EXTRA_MAX,
  type CakeExtrasLive,
  cakeParamMissing,
  ifbDirectNow,
  sparseAheadChoices,
  sparseAheadLabel,
  sparseAheadNow,
  wakeSlackChoices,
  wakeSlackLabel,
  wakeSlackNow,
} from './cake-extras';
import { cakeTargetMs, NO_SPLIT_GSO_KBIT, takesWhole } from './gso';
import { linkPresets, lowMemlimit } from './model';
import { multiQueueThresholdKbit, usesMultiQueue } from './multi-queue';

export type TabId = Direction | 'line' | 'queue';
const tabs: { id: TabId; label: string; icon: LucideIcon }[] = [
  {
    id: 'down',
    get label(): string {
      return tx('sqm', 'direction.download');
    },
    icon: ArrowDownIcon,
  },
  {
    id: 'up',
    get label(): string {
      return tx('sqm', 'direction.upload');
    },
    icon: ArrowUpIcon,
  },
  {
    id: 'line',
    get label(): string {
      return tx('sqm', 'sheet.tab.line');
    },
    icon: CableIcon,
  },
  {
    id: 'queue',
    get label(): string {
      return tx('sqm', 'sheet.tab.queue');
    },
    icon: ListIcon,
  },
];

const tins: Record<string, string> = {
  get besteffort(): string {
    return tx('sqm', 'sheet.tins.besteffort');
  },
  get diffserv3(): string {
    return tx('sqm', 'sheet.tins.diffserv3');
  },
  get diffserv4(): string {
    return tx('sqm', 'sheet.tins.diffserv4');
  },
  get diffserv8(): string {
    return tx('sqm', 'sheet.tins.diffserv8');
  },
  get precedence(): string {
    return tx('sqm', 'sheet.tins.precedence');
  },
};
const tinsShort: Record<string, string> = {
  get besteffort(): string {
    return tx('sqm', 'sheet.tins.besteffort');
  },
  get diffserv3(): string {
    return tx('sqm', 'sheet.tinsShort.diffserv3');
  },
  get diffserv4(): string {
    return tx('sqm', 'sheet.tinsShort.diffserv4');
  },
  get diffserv8(): string {
    return tx('sqm', 'sheet.tinsShort.diffserv8');
  },
  get precedence(): string {
    return tx('sqm', 'sheet.tinsShort.precedence');
  },
};
const isolation: Record<string, string> = {
  get 'triple-isolate'(): string {
    return tx('sqm', 'sheet.isolation.tripleIsolate');
  },
  get 'dual-dsthost'(): string {
    return tx('sqm', 'sheet.isolation.dualDsthost');
  },
  get 'dual-srchost'(): string {
    return tx('sqm', 'sheet.isolation.dualSrchost');
  },
  get hosts(): string {
    return tx('sqm', 'sheet.isolation.hosts');
  },
  get srchost(): string {
    return tx('sqm', 'sheet.isolation.srchost');
  },
  get dsthost(): string {
    return tx('sqm', 'sheet.isolation.dsthost');
  },
  get flows(): string {
    return tx('sqm', 'sheet.isolation.flows');
  },
  get flowblind(): string {
    return tx('sqm', 'sheet.isolation.flowblind');
  },
};
const isolationShort: Record<string, string> = {
  get 'triple-isolate'(): string {
    return tx('sqm', 'sheet.isolationShort.tripleIsolate');
  },
  get 'dual-dsthost'(): string {
    return tx('sqm', 'sheet.isolationShort.dualDsthost');
  },
  get 'dual-srchost'(): string {
    return tx('sqm', 'sheet.isolationShort.dualDsthost');
  },
  get hosts(): string {
    return tx('sqm', 'sheet.isolationShort.hosts');
  },
  get srchost(): string {
    return tx('sqm', 'sheet.isolationShort.srchost');
  },
  get dsthost(): string {
    return tx('sqm', 'sheet.isolationShort.dsthost');
  },
  get flows(): string {
    return tx('sqm', 'sheet.isolationShort.flows');
  },
  get flowblind(): string {
    return tx('sqm', 'sheet.isolation.flowblind');
  },
};
const rttLabels: Record<string, string> = {
  datacentre: '100 µs',
  lan: '1 ms',
  metro: '10 ms',
  regional: '30 ms',
  internet: '100 ms',
  oceanic: '300 ms',
  satellite: '1 s',
  get interplanetary(): string {
    return tx('sqm', 'sheet.rtt.interplanetary');
  },
};
const verbosities = [
  {
    value: '0',
    get label(): string {
      return tx('sqm', 'sheet.verbosity.silent');
    },
  },
  {
    value: '1',
    get label(): string {
      return tx('sqm', 'sheet.verbosity.errors');
    },
  },
  {
    value: '2',
    get label(): string {
      return tx('sqm', 'sheet.verbosity.warnings');
    },
  },
  {
    value: '5',
    get label(): string {
      return tx('sqm', 'sheet.verbosity.info');
    },
  },
  {
    value: '8',
    get label(): string {
      return tx('sqm', 'sheet.verbosity.debug');
    },
  },
  {
    value: '10',
    get label(): string {
      return tx('sqm', 'sheet.verbosity.trace');
    },
  },
];

// Radix's Select can't hold '' as a value
const DEFAULT = '__default';
const enc = (v: string): string => (v === '' ? DEFAULT : v);
const dec = (v: string): string => (v === DEFAULT ? '' : v);

interface Option<T extends string> {
  value: T;
  label: string;
}

function Pick<T extends string>({
  id,
  value,
  options,
  onChange,
  disabled = false,
}: {
  id: string;
  value: T;
  options: readonly Option<T>[];
  onChange: (value: T) => void;
  disabled?: boolean;
}): ReactElement {
  // a value set by hand that no option names is shown as it is
  const all: readonly Option<string>[] = options.some((o) => o.value === value) ? options : [...options, { value, label: value }];
  return (
    <Select
      value={enc(value)}
      disabled={disabled}
      onValueChange={(v) => {
        onChange(dec(v) as T);
      }}
    >
      <SelectTrigger id={id}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {all.map((o) => (
          <SelectItem key={enc(o.value)} value={enc(o.value)}>
            {o.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

function Changed({ on }: { on: boolean }): ReactElement | null {
  if (!on) return null;
  return (
    <span className="ml-auto flex items-center gap-1 text-xs font-medium text-primary">
      <span className="size-1.5 rounded-full bg-primary" />
      {tx('sqm', 'sheet.changed')}
    </span>
  );
}

function Row({
  id,
  label,
  opt,
  hint,
  error,
  changed,
  children,
}: {
  id: string;
  label: string;
  opt: string;
  hint?: ReactNode;
  error?: string | undefined;
  changed: boolean;
  children: ReactNode;
}): ReactElement {
  return (
    <div className="grid gap-1.5">
      <div className="flex items-center gap-2 text-sm font-medium">
        <label htmlFor={id}>{label}</label>
        <Opt>{opt}</Opt>
        <Changed on={changed} />
      </div>
      {children}
      {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
      {hint !== undefined && <p className="text-xs text-muted-foreground">{hint}</p>}
    </div>
  );
}

function SwitchField({
  id,
  label,
  opt,
  hint,
  checked,
  changed,
  error,
  disabled = false,
  onChange,
}: {
  id: string;
  label: string;
  opt: string;
  hint?: ReactNode;
  checked: boolean;
  changed: boolean;
  error?: string | undefined;
  disabled?: boolean;
  onChange: (on: boolean) => void;
}): ReactElement {
  return (
    <div className={cn('flex items-start gap-3', disabled && 'opacity-60')}>
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <div className="flex items-center gap-2 text-sm font-medium">
          <label htmlFor={id}>{label}</label>
          <Opt>{opt}</Opt>
          <Changed on={changed} />
        </div>
        {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
        {hint !== undefined && <p className="text-xs text-muted-foreground">{hint}</p>}
      </div>
      <Switch id={id} className="mt-0.5" checked={checked} disabled={disabled} onCheckedChange={onChange} />
    </div>
  );
}

function Group({ title, children }: { title: string; children: ReactNode }): ReactElement {
  return (
    <section className="flex flex-col gap-4 border-t pt-5 first:border-t-0 first:pt-0">
      <h3 className="text-sm font-semibold">{title}</h3>
      {children}
    </section>
  );
}

/** The command sqm-scripts runs for a direction, and what CAKE makes of it. */
function CakePreview({ f, data, dir }: { f: AdvancedForm; data: AdvancedData; dir: Direction }): ReactElement {
  const { sqm, opts } = cakeCommand(f, data, dir);
  const e = cakeEffect([...sqm, ...opts]);
  const target = cakeTargetMs(e.rtt in rttLabels ? e.rtt : `rtt ${e.rtt}`);
  const dev = dir === 'down' ? `ifb4${data.device}`.slice(0, 15) : data.device;
  const chips = [
    tinsShort[e.diffserv] ?? e.diffserv,
    isolationShort[e.isolation] ?? e.isolation,
    e.nat === 'nat' ? tx('sqm', 'sheet.chip.nat') : tx('sqm', 'sheet.chip.noNat'),
    e.wash === 'wash'
      ? dir === 'down' && data.dscpRestore
        ? tx('sqm', 'advancedSheet.devicesOwnDSCP')
        : tx('sqm', 'sheet.chip.wash')
      : tx('sqm', 'sheet.chip.noWash'),
    ...(dir === 'down'
      ? [
          e.ingress === 'ingress'
            ? tx('sqm', 'advancedSheet.countsDroppedPackets')
            : tx('sqm', 'advancedSheet.droppedPacketsNotCounted'),
        ]
      : []),
    ...(e.ackFilter === 'no-ack-filter'
      ? []
      : [e.ackFilter === 'ack-filter' ? tx('sqm', 'sheet.chip.ackFilter') : tx('sqm', 'sheet.chip.ackAggressive')]),
    e.gso === 'no-split-gso'
      ? tx('sqm', 'advancedSheet.groupedPacketsKeptWhole')
      : tx('sqm', 'advancedSheet.groupedPacketsSplitUp'),
    tx('sqm', 'advancedSheet.target', {
      value:
        target === null
          ? '?'
          : target < 1
            ? `${String(Math.round(target * 1000))} µs`
            : `${String(Math.round(target * 10) / 10)} ms`,
    }),
  ];
  return (
    <div className="overflow-hidden rounded-lg border bg-card">
      <div className="flex items-center justify-between gap-2 border-b px-3 py-1.5 text-xs text-muted-foreground">
        <span>{tx('sqm', 'sheet.preview.title')}</span>
        <span className="font-mono">{dev}</span>
      </div>
      <p className="px-3 py-2 font-mono text-xs leading-5 break-words">
        <span className="text-muted-foreground">{`tc qdisc add dev ${dev} root `}</span>
        <span className="text-muted-foreground">{sqm.join(' ')}</span>
        {opts.length > 0 && <span className="text-primary"> {opts.join(' ')}</span>}
      </p>
      <div className="flex flex-wrap gap-1.5 border-t px-3 py-2">
        {chips.map((c) => (
          <Badge key={c} variant="secondary" className="font-normal">
            {c}
          </Badge>
        ))}
      </div>
      <p className="border-t px-3 py-1.5 text-xs text-muted-foreground">
        {tx('sqm', 'advancedSheet.greyFromSqmScriptsAndTheOther')}{' '}
        <span className="text-primary">{tx('sqm', 'advancedSheet.highlighted')}</span>
        {tx('sqm', 'advancedSheet.thisDirectionsOptions')}
        {dir === 'down' ? 'iqdisc_opts' : 'eqdisc_opts'}
        {tx('sqm', 'advancedSheet.cAKETakesTheLastOfEachKind')}
      </p>
    </div>
  );
}

function DirectionTab({
  id,
  dir,
  f,
  data,
  errors,
  rssNote,
  cakeLive,
  setDir,
  set,
}: {
  id: string;
  dir: Direction;
  f: AdvancedForm;
  data: AdvancedData;
  errors: AdvancedErrors;
  /** why the download's queues don't spread over the CPUs now, when they don't */
  rssNote: string | undefined;
  /** what sch_cake has now, for the experimental setting; undefined until the router said */
  cakeLive: CakeExtrasLive | undefined;
  setDir: <K extends keyof DirectionForm>(dir: Direction, key: K, value: DirectionForm[K]) => void;
  set: <K extends keyof AdvancedForm>(key: K, value: AdvancedForm[K]) => void;
}): ReactElement {
  const d = f[dir];
  const was = data.form[dir];
  const down = dir === 'down';
  const fid = (k: string): string => `${id}-${dir}-${k}`;
  const ch = (k: keyof DirectionForm): boolean => d[k] !== was[k];
  const rttChoice = d.rtt === '' || (RTT_PRESETS as readonly string[]).includes(d.rtt) ? d.rtt : 'custom';
  const scriptTin = scriptTins(f.script, dir, f.squashIngress);
  const mq = downloadMq(f, data);
  return (
    <>
      <CakePreview f={f} data={data} dir={dir} />
      {down && (
        <Group title={tx('sqm', 'sheet.group.queues')}>
          <Row
            id={fid('mq')}
            label={tx('sqm', 'sheet.mq.label')}
            opt="use_mq"
            changed={f.multiQueue !== data.form.multiQueue}
            hint={
              <>
                {tx('sqm', 'advancedSheet.oneCAKEPerNetworkCardQueueSharing')}{' '}
                {data.pppoe
                  ? tx('sqm', 'advancedSheet.yourLineIsPPPoERSSCantSpread')
                  : tx('sqm', 'advancedSheet.multiQueueEthernetWhy')}
                {multiQueueThresholdKbit(data.pppoe, data.priority) / 1000}{' '}
                {tx('sqm', 'advancedSheet.mbitSInMilkFlintsSteeringLayoutsDownloads')}
                {rssNote !== undefined && mq && <span className="mt-1 block text-warning">{rssNote}</span>}
              </>
            }
          >
            <Pick
              id={fid('mq')}
              value={f.multiQueue}
              options={[
                {
                  value: 'auto',
                  label: tx('sqm', 'advancedSheet.automaticAt', {
                    value: usesMultiQueue(data.downloadKbit, 'auto', data.pppoe, data.priority)
                      ? tx('common', 'on')
                      : tx('common', 'off'),
                    value2: formatBitrate(data.downloadKbit * 1000),
                  }),
                },
                { value: 'on', label: tx('sqm', 'sheet.mq.on') },
                { value: 'off', label: tx('sqm', 'sheet.mq.off') },
              ]}
              onChange={(v) => {
                set('multiQueue', v);
              }}
            />
          </Row>
        </Group>
      )}
      <Group title={tx('sqm', 'sheet.group.tins')}>
        <Row
          id={fid('diffserv')}
          label={tx('sqm', 'sheet.diffserv.label')}
          opt="diffserv"
          changed={ch('diffserv')}
          hint={tx('sqm', 'sheet.diffserv.hint')}
        >
          <Pick
            id={fid('diffserv')}
            value={d.diffserv}
            options={[
              { value: '', label: tx('sqm', 'advancedSheet.fromTheMode', { value: tins[scriptTin] ?? scriptTin }) },
              ...Object.entries(tins).map(([value, label]) => ({ value, label: `${label} (${value})` })),
            ]}
            onChange={(v) => {
              setDir(dir, 'diffserv', v);
            }}
          />
        </Row>
        <Row
          id={fid('isolation')}
          label={tx('sqm', 'sheet.isolation.label')}
          opt="flowmode"
          changed={ch('isolation')}
          hint={tx('sqm', 'advancedSheet.howCAKESharesTheSpeedOutGives', {
            value: down ? 'dual-dsthost' : 'dual-srchost',
            value2: down ? tx('sqm', 'advancedSheet.ofTheDownload') : tx('sqm', 'advancedSheet.ofTheUpload'),
          })}
        >
          <Pick
            id={fid('isolation')}
            value={d.isolation}
            options={[
              { value: '', label: tx('sqm', 'sheet.isolation.default') },
              ...Object.entries(isolation).map(([value, label]) => ({ value, label: `${label} (${value})` })),
            ]}
            onChange={(v) => {
              setDir(dir, 'isolation', v);
            }}
          />
        </Row>
        <Row
          id={fid('nat')}
          label={tx('sqm', 'sheet.nat.label')}
          opt="nat"
          changed={ch('nat')}
          hint={tx('sqm', 'sheet.nat.hint')}
        >
          <Pick
            id={fid('nat')}
            value={d.nat}
            options={[
              { value: '', label: tx('sqm', 'sheet.nat.default') },
              { value: 'nat', label: tx('sqm', 'sheet.nat.on') },
              { value: 'nonat', label: tx('sqm', 'sheet.nat.off') },
            ]}
            onChange={(v) => {
              setDir(dir, 'nat', v);
            }}
          />
        </Row>
      </Group>
      <Group title={tx('sqm', 'sheet.group.dscp')}>
        {down && (
          <>
            <SwitchField
              id={fid('squash_dscp')}
              label={tx('sqm', 'sheet.squashDscp.label')}
              opt="squash_dscp"
              checked={f.squashDscp}
              changed={f.squashDscp !== data.form.squashDscp}
              disabled={data.dscpRestore}
              hint={
                data.dscpRestore
                  ? tx('sqm', 'advancedSheet.keptOnForKeepDevicesPrioritiesOn')
                  : tx('sqm', 'sheet.squashDscp.hint')
              }
              onChange={(v) => {
                set('squashDscp', v);
              }}
            />
            <SwitchField
              id={fid('squash_ingress')}
              label={tx('sqm', 'sheet.squashIngress.label')}
              opt="squash_ingress"
              checked={!f.squashIngress}
              changed={f.squashIngress !== data.form.squashIngress}
              disabled={data.dscpRestore}
              hint={
                data.dscpRestore
                  ? tx('sqm', 'advancedSheet.followsPrioritiseByTrafficTypeWhileKeep')
                  : tx('sqm', 'sheet.squashIngress.hint')
              }
              onChange={(v) => {
                set('squashIngress', !v);
              }}
            />
          </>
        )}
        <Row
          id={fid('wash')}
          label={down ? tx('sqm', 'sheet.wash.labelDown') : tx('sqm', 'sheet.squashDscp.label')}
          opt="wash · nowash"
          changed={ch('wash')}
          hint={
            !down
              ? tx('sqm', 'sheet.wash.hintUp')
              : !data.dscpRestore
                ? tx('sqm', 'sheet.wash.hintDown')
                : d.wash === 'nowash'
                  ? tx('sqm', 'advancedSheet.keepDevicesPrioritiesOnDownloadsCantWork')
                  : tx('sqm', 'advancedSheet.keptAsClearDSCPMarksForKeep')
          }
        >
          <Pick
            id={fid('wash')}
            value={d.wash}
            // the restore happens where CAKE washes: nowash would turn it off
            disabled={down && data.dscpRestore && d.wash !== 'nowash'}
            options={[
              {
                value: '',
                label: down
                  ? tx('sqm', 'advancedSheet.sameAsClearDSCPMarks', {
                      value: f.squashDscp ? tx('common', 'on') : tx('common', 'off'),
                    })
                  : tx('sqm', 'sheet.wash.defaultUp'),
              },
              { value: 'wash', label: tx('sqm', 'sheet.wash.wash') },
              { value: 'nowash', label: tx('sqm', 'sheet.wash.nowash') },
            ]}
            onChange={(v) => {
              setDir(dir, 'wash', v);
            }}
          />
        </Row>
      </Group>
      <Group title={tx('sqm', 'sheet.group.packets')}>
        <Row
          id={fid('ack')}
          label={tx('sqm', 'sheet.chip.ackFilter')}
          opt="ack-filter"
          changed={ch('ackFilter')}
          hint={
            down
              ? tx('sqm', 'advancedSheet.youProbablyDontWantThisOnHere')
              : tx('sqm', 'advancedSheet.downloadsSendSmallAcknowledgementsACKsBackUp')
          }
        >
          <Pick
            id={fid('ack')}
            value={d.ackFilter}
            options={[
              { value: '', label: tx('sqm', 'sheet.ack.default') },
              { value: 'ack-filter', label: tx('sqm', 'sheet.ack.on') },
              { value: 'ack-filter-aggressive', label: tx('sqm', 'sheet.ack.aggressive') },
              // the same as the default: offered only when it's what's set
              ...(d.ackFilter === 'no-ack-filter'
                ? [{ value: 'no-ack-filter' as const, label: tx('sqm', 'sheet.ack.off') }]
                : []),
            ]}
            onChange={(v) => {
              setDir(dir, 'ackFilter', v);
            }}
          />
        </Row>
        {down ? (
          <Row
            id={fid('whole')}
            label={tx('sqm', 'advancedSheet.groupedPackets')}
            opt="split-gso · no-split-gso"
            changed={f.whole !== data.form.whole}
            hint={tx('sqm', 'advancedSheet.groupedPacketsWhy', { value: String(NO_SPLIT_GSO_KBIT[data.priority] / 1000) })}
          >
            <Pick
              id={fid('whole')}
              value={f.whole}
              options={[
                {
                  value: 'auto',
                  label: tx('sqm', 'advancedSheet.automaticAt', {
                    value: takesWhole(data.downloadKbit, 'auto', data.priority)
                      ? tx('sqm', 'advancedSheet.keptWhole')
                      : tx('sqm', 'advancedSheet.splitUp'),
                    value2: formatBitrate(data.downloadKbit * 1000),
                  }),
                },
                { value: 'on', label: tx('sqm', 'advancedSheet.alwaysKeepWholeNoSplitGso') },
                { value: 'off', label: tx('sqm', 'advancedSheet.alwaysSplitUpSplitGso') },
              ]}
              onChange={(v) => {
                set('whole', v);
              }}
            />
          </Row>
        ) : (
          <Row
            id={fid('gso')}
            label={tx('sqm', 'advancedSheet.groupedPackets')}
            opt="split-gso · no-split-gso"
            changed={ch('gso')}
            hint={tx('sqm', 'advancedSheet.bigPacketsTheRouterSendsOrForwards')}
          >
            <Pick
              id={fid('gso')}
              value={d.gso}
              options={[
                { value: '', label: tx('sqm', 'advancedSheet.splitUpCAKEsDefault') },
                { value: 'no-split-gso', label: tx('sqm', 'advancedSheet.keepWholeNoSplitGso') },
                // the same as the default: offered only when it's what's set
                ...(d.gso === 'split-gso'
                  ? [{ value: 'split-gso' as const, label: tx('sqm', 'advancedSheet.splitUpSplitGso') }]
                  : []),
              ]}
              onChange={(v) => {
                setDir(dir, 'gso', v);
              }}
            />
          </Row>
        )}
        {down && (
          <>
            <SwitchField
              id={fid('ingress')}
              label={tx('sqm', 'advancedSheet.countDroppedPacketsIngressMode')}
              opt="ingress"
              checked={d.ingress === 'ingress'}
              changed={ch('ingress')}
              hint={tx('sqm', 'advancedSheet.ingressModeWhy')}
              onChange={(v) => {
                setDir(dir, 'ingress', v ? 'ingress' : '');
              }}
            />
            <SwitchField
              id={fid('autorate')}
              label={tx('sqm', 'advancedSheet.adaptToTheLinesSpeed')}
              opt="autorate-ingress"
              checked={d.autorate}
              changed={ch('autorate')}
              error={errors['down.autorate']}
              // multi-queue CAKE can't: one set in LuCI can still be turned off
              disabled={mq && !d.autorate}
              hint={tx('sqm', 'advancedSheet.cAKEMeasuresHowFastDownloadsArriveAnd', {
                value: mq ? tx('sqm', 'advancedSheet.notWithMultiQueueCAKEWhichThe') : '',
              })}
              onChange={(v) => {
                setDir(dir, 'autorate', v);
              }}
            />
          </>
        )}
      </Group>
      <Group title={tx('sqm', 'sheet.group.timing')}>
        <Row
          id={fid('rtt')}
          label={tx('sqm', 'sheet.rtt.label')}
          opt="rtt"
          changed={ch('rtt')}
          error={errors[`${dir}.rtt`]}
          hint={tx('sqm', 'sheet.rtt.hint')}
        >
          <div className="flex gap-2">
            <Pick
              id={fid('rtt')}
              value={rttChoice}
              options={[
                { value: '', label: tx('sqm', 'sheet.rtt.default') },
                ...RTT_PRESETS.map((p) => ({ value: p, label: `${rttLabels[p] ?? p} (${p})` })),
                { value: 'custom', label: tx('sqm', 'sheet.rtt.custom') },
              ]}
              onChange={(v) => {
                setDir(dir, 'rtt', v === 'custom' ? (rttChoice === 'custom' ? d.rtt : '50ms') : v);
              }}
            />
            {rttChoice === 'custom' && (
              <Input
                aria-label={tx('sqm', 'sheet.rtt.input')}
                className="w-28 shrink-0 tabular"
                value={d.rtt}
                aria-invalid={errors[`${dir}.rtt`] !== undefined}
                onChange={(e) => {
                  setDir(dir, 'rtt', e.target.value.trim());
                }}
              />
            )}
          </div>
        </Row>
        <Row
          id={fid('memlimit')}
          label={tx('sqm', 'sheet.memlimit.label')}
          opt="memlimit"
          changed={ch('memlimit')}
          error={errors[`${dir}.memlimit`]}
          hint={down ? tx('sqm', 'sheet.memlimit.hintDown') : tx('sqm', 'advancedSheet.howMuchTheQueueMayHoldBefore')}
        >
          <div className="flex gap-2">
            <Input
              id={fid('memlimit')}
              className="tabular"
              placeholder={tx('sqm', 'sheet.memlimit.placeholder')}
              value={d.memlimit}
              aria-invalid={errors[`${dir}.memlimit`] !== undefined}
              onChange={(e) => {
                setDir(dir, 'memlimit', e.target.value.trim());
              }}
            />
            {!down && (
              <Button
                type="button"
                variant="outline"
                className="shrink-0"
                disabled={d.memlimit === String(lowMemlimit(data.uploadKbit))}
                onClick={() => {
                  setDir(dir, 'memlimit', String(lowMemlimit(data.uploadKbit)));
                }}
              >
                {tx('sqm', 'sheet.memlimit.low')}
              </Button>
            )}
          </div>
        </Row>
      </Group>
      <Group title={tx('sqm', 'sheet.group.more')}>
        <Row
          id={fid('fwmark')}
          label={tx('sqm', 'sheet.fwmark.label')}
          opt="fwmark"
          changed={ch('fwmark')}
          error={errors[`${dir}.fwmark`]}
          hint={tx('sqm', 'sheet.fwmark.hint')}
        >
          <Input
            id={fid('fwmark')}
            className="font-mono"
            placeholder={tx('sqm', 'page.multiQueue.off')}
            value={d.fwmark}
            aria-invalid={errors[`${dir}.fwmark`] !== undefined}
            onChange={(e) => {
              setDir(dir, 'fwmark', e.target.value.trim());
            }}
          />
        </Row>
        <Row
          id={fid('extra')}
          label={tx('sqm', 'sheet.extra.label')}
          opt={down ? 'iqdisc_opts' : 'eqdisc_opts'}
          changed={ch('extra')}
          error={errors[`${dir}.extra`]}
          hint={tx('sqm', 'sheet.extra.hint')}
        >
          <Input
            id={fid('extra')}
            className="font-mono"
            placeholder={tx('sqm', 'sheet.extra.placeholder')}
            value={d.extra}
            aria-invalid={errors[`${dir}.extra`] !== undefined}
            onChange={(e) => {
              setDir(dir, 'extra', e.target.value);
            }}
          />
        </Row>
      </Group>
      {down && <ExperimentalGroup id={id} f={f} data={data} live={cakeLive} errors={errors} set={set} />}
    </>
  );
}

const notYetText = (): string => tx('sqm', 'advancedSheet.thisImageDoesntHaveItYet');

/** A line under an experimental setting: why it can't be switched, or what sch_cake has now when that isn't what's saved. */
function Note({ children }: { children: ReactNode }): ReactElement {
  return <span className="mt-1 block font-medium text-foreground">{children}</span>;
}

/** One of sch_cake's own settings, in µs: the choices, or Custom with a figure to type. It takes effect at once. */
function MicrosecondsRow({
  id,
  label,
  opt,
  hint,
  value,
  was,
  choices,
  choiceLabel,
  inputLabel,
  missing,
  now,
  error,
  onChange,
}: {
  id: string;
  label: string;
  opt: string;
  hint: string;
  value: string;
  was: string;
  choices: readonly string[];
  choiceLabel: (value: string) => string;
  inputLabel: string;
  /** sch_cake is loaded, and doesn't have it */
  missing: boolean;
  /** what sch_cake has, when that isn't what's saved */
  now: string | undefined;
  error: string | undefined;
  onChange: (value: string) => void;
}): ReactElement {
  // Custom stays picked while its figure is typed, through ones the list has (100 on the way to 1000)
  const [custom, setCustom] = useState(() => !choices.includes(value));
  const choice = custom || !choices.includes(value) ? 'custom' : value;
  return (
    <Row
      id={id}
      label={label}
      opt={opt}
      changed={value !== was}
      error={error}
      hint={
        <>
          {hint}
          {missing && <Note>{notYetText()}</Note>}
          {now !== undefined && <Note>{now}</Note>}
        </>
      }
    >
      <div className="flex gap-2">
        <Pick
          id={id}
          value={choice}
          disabled={missing && value === ''}
          options={[
            ...choices.map((v) => ({ value: v, label: choiceLabel(v) })),
            { value: 'custom', label: tx('sqm', 'advancedSheet.custom') },
          ]}
          onChange={(v) => {
            setCustom(v === 'custom');
            // Custom starts from the figure picked before it, to change
            if (v !== 'custom') onChange(v);
          }}
        />
        {choice === 'custom' && (
          <div className="flex shrink-0 items-center gap-1.5">
            <Input
              aria-label={inputLabel}
              inputMode="numeric"
              className="w-24 tabular"
              placeholder={`1–${String(CAKE_EXTRA_MAX)}`}
              value={value}
              aria-invalid={error !== undefined}
              onChange={(e) => {
                onChange(e.target.value.trim());
              }}
            />
            <span className="text-sm text-muted-foreground">{tx('sqm', 'advancedSheet.s2')}</span>
          </div>
        )}
      </div>
    </Row>
  );
}

/** The download's experimental setting. */
function ExperimentalGroup({
  id,
  f,
  data,
  live,
  errors,
  set,
}: {
  id: string;
  f: AdvancedForm;
  data: AdvancedData;
  live: CakeExtrasLive | undefined;
  errors: AdvancedErrors;
  set: <K extends keyof AdvancedForm>(key: K, value: AdvancedForm[K]) => void;
}): ReactElement {
  return (
    <Group title={tx('sqm', 'advancedSheet.experimental')}>
      <p className="-mt-2 text-xs text-muted-foreground">
        {tx('sqm', 'advancedSheet.offByDefaultForTryingOut')}
        {live !== undefined && !live.loaded && tx('sqm', 'advancedSheet.smartQueueHasntRunSinceTheRouter')}
      </p>
      <MicrosecondsRow
        id={`${id}-down-sparseAhead`}
        label={tx('sqm', 'advancedSheet.letANewFlowsFirstPacketsGo')}
        opt="sparse_ahead"
        hint={`${tx('sqm', 'advancedSheet.aDownloadsPacketsHaveAlreadyCrossedYour')} ${String(CAKE_EXTRA_MAX)} ${tx('sqm', 'advancedSheet.s')}`}
        value={f.sparseAhead}
        was={data.form.sparseAhead}
        choices={sparseAheadChoices}
        choiceLabel={sparseAheadLabel}
        inputLabel={tx('sqm', 'advancedSheet.microsecondsAhead')}
        missing={cakeParamMissing(live?.sparseAhead, live)}
        now={sparseAheadNow(data.form.sparseAhead, live)}
        error={errors['sparseAhead']}
        onChange={(v) => {
          set('sparseAhead', v);
        }}
      />
    </Group>
  );
}

function LineTab({
  id,
  f,
  data,
  errors,
  set,
  setF,
}: {
  id: string;
  f: AdvancedForm;
  data: AdvancedData;
  errors: AdvancedErrors;
  set: <K extends keyof AdvancedForm>(key: K, value: AdvancedForm[K]) => void;
  setF: (update: (f: AdvancedForm) => AdvancedForm) => void;
}): ReactElement {
  const was = data.form;
  const ptm = f.down.ptm && f.up.ptm;
  const stab = f.llam === 'tc_stab';
  return (
    <>
      <Group title={tx('sqm', 'sheet.group.fillIn')}>
        <div className="flex flex-wrap gap-1.5">
          {Object.values(linkPresets).map((p) => (
            <button
              key={p.label}
              type="button"
              className="rounded-md border px-2.5 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
              onClick={() => {
                setF((x) => fillLinkPreset(x, p, data.device));
              }}
            >
              {p.label}
            </button>
          ))}
        </div>
        <p className="text-xs text-muted-foreground">{tx('sqm', 'sheet.fillIn.hint')}</p>
      </Group>
      <Group title={tx('sqm', 'sheet.group.linkLayer')}>
        <Row
          id={`${id}-linklayer`}
          label={tx('sqm', 'sheet.group.linkLayer')}
          opt="linklayer"
          changed={f.linklayer !== was.linklayer}
        >
          <Pick
            id={`${id}-linklayer`}
            value={f.linklayer}
            options={[
              { value: 'none', label: tx('sqm', 'sheet.linklayer.none') },
              { value: 'ethernet', label: tx('sqm', 'sheet.linklayer.ethernet') },
              { value: 'atm', label: tx('sqm', 'sheet.linklayer.atm') },
            ]}
            onChange={(v) => {
              set('linklayer', v);
            }}
          />
        </Row>
        <div className="grid gap-4 sm:grid-cols-2">
          <Row
            id={`${id}-overhead`}
            label={tx('sqm', 'sheet.overhead.label')}
            opt="overhead"
            changed={f.overhead !== was.overhead}
            error={errors['overhead']}
            hint={tx('sqm', 'sheet.overhead.hint')}
          >
            <Input
              id={`${id}-overhead`}
              inputMode="numeric"
              className="tabular"
              value={f.overhead}
              aria-invalid={errors['overhead'] !== undefined}
              onChange={(e) => {
                set('overhead', e.target.value.trim());
              }}
            />
          </Row>
          <Row
            id={`${id}-mpu`}
            label={tx('sqm', 'sheet.mpu.label')}
            opt="tcMPU"
            changed={f.mpu !== was.mpu}
            error={errors['mpu']}
            hint={tx('sqm', 'sheet.mpu.hint')}
          >
            <Input
              id={`${id}-mpu`}
              inputMode="numeric"
              className="tabular"
              placeholder="0"
              value={f.mpu}
              aria-invalid={errors['mpu'] !== undefined}
              onChange={(e) => {
                set('mpu', e.target.value.trim());
              }}
            />
          </Row>
        </div>
        <SwitchField
          id={`${id}-ptm`}
          label={tx('sqm', 'sheet.ptm.label')}
          opt="ptm"
          checked={ptm}
          changed={f.down.ptm !== was.down.ptm || f.up.ptm !== was.up.ptm}
          hint={tx('sqm', 'sheet.ptm.hint')}
          onChange={(v) => {
            setF((x) => ({ ...x, down: { ...x.down, ptm: v }, up: { ...x.up, ptm: v } }));
          }}
        />
      </Group>
      <Group title={tx('sqm', 'sheet.group.applied')}>
        <Row
          id={`${id}-llam`}
          label={tx('sqm', 'sheet.llam.label')}
          opt="linklayer_adaptation_mechanism"
          changed={f.llam !== was.llam}
          hint={tx('sqm', 'sheet.llam.hint')}
        >
          <Pick
            id={`${id}-llam`}
            value={f.llam}
            options={[
              { value: '', label: tx('sqm', 'sheet.llam.default') },
              { value: 'default', label: tx('sqm', 'sheet.llam.default') },
              { value: 'cake', label: tx('sqm', 'sheet.llam.cake') },
              { value: 'tc_stab', label: tx('sqm', 'sheet.llam.stab') },
            ].filter((o) => o.value !== 'default' || f.llam === 'default')}
            onChange={(v) => {
              set('llam', v);
            }}
          />
        </Row>
        {stab && (
          <div className="grid gap-4 sm:grid-cols-2">
            <Row
              id={`${id}-mtu`}
              label={tx('sqm', 'sheet.mtu.label')}
              opt="tcMTU"
              changed={f.mtu !== was.mtu}
              error={errors['mtu']}
            >
              <Input
                id={`${id}-mtu`}
                inputMode="numeric"
                className="tabular"
                placeholder="2047"
                value={f.mtu}
                aria-invalid={errors['mtu'] !== undefined}
                onChange={(e) => {
                  set('mtu', e.target.value.trim());
                }}
              />
            </Row>
            <Row
              id={`${id}-tsize`}
              label={tx('sqm', 'sheet.tsize.label')}
              opt="tcTSIZE"
              changed={f.tsize !== was.tsize}
              error={errors['tsize']}
            >
              <Input
                id={`${id}-tsize`}
                inputMode="numeric"
                className="tabular"
                placeholder="512"
                value={f.tsize}
                aria-invalid={errors['tsize'] !== undefined}
                onChange={(e) => {
                  set('tsize', e.target.value.trim());
                }}
              />
            </Row>
          </div>
        )}
      </Group>
    </>
  );
}

function QueueTab({
  id,
  f,
  data,
  live,
  errors,
  set,
}: {
  id: string;
  f: AdvancedForm;
  data: AdvancedData;
  live: CakeExtrasLive | undefined;
  errors: AdvancedErrors;
  set: <K extends keyof AdvancedForm>(key: K, value: AdvancedForm[K]) => void;
}): ReactElement {
  const was = data.form;
  const ifbNow = ifbDirectNow(was.ifbDirect, live);
  return (
    <>
      <Group title={tx('sqm', 'advancedSheet.sqmScripts')}>
        <Row
          id={`${id}-script`}
          label={tx('sqm', 'sheet.script.label')}
          opt="script"
          changed={f.script !== was.script}
          hint={tx('sqm', 'sheet.script.hint')}
        >
          <Pick
            id={`${id}-script`}
            value={f.script}
            options={[
              { value: 'piece_of_cake.qos', label: tx('sqm', 'sheet.script.piece') },
              { value: 'layer_cake.qos', label: tx('sqm', 'sheet.script.layer') },
            ]}
            onChange={(v) => {
              set('script', v);
            }}
          />
        </Row>
        <Row
          id={`${id}-mq`}
          label={tx('sqm', 'sheet.mqEgress.label')}
          opt="use_mq_egress"
          changed={f.mqEgress !== was.mqEgress}
          hint={tx('sqm', 'sheet.mqEgress.hint')}
        >
          <Pick
            id={`${id}-mq`}
            value={f.mqEgress}
            options={[
              {
                value: '',
                label: tx('sqm', 'advancedSheet.likeDownloadsUseMq', {
                  value: downloadMq(f, data) ? tx('common', 'on') : tx('common', 'off'),
                }),
              },
              { value: '1', label: tx('sqm', 'page.multiQueue.on') },
              { value: '0', label: tx('sqm', 'page.multiQueue.off') },
            ]}
            onChange={(v) => {
              set('mqEgress', v);
            }}
          />
        </Row>
      </Group>
      <Group title={tx('sqm', 'advancedSheet.cake')}>
        <MicrosecondsRow
          id={`${id}-wakeSlack`}
          label={tx('sqm', 'cakeExtras.wakeSlack.label')}
          opt="wake_slack"
          hint={tx('sqm', 'cakeExtras.wakeSlack.hint', { max: String(CAKE_EXTRA_MAX) })}
          value={f.wakeSlack}
          was={was.wakeSlack}
          choices={wakeSlackChoices}
          choiceLabel={wakeSlackLabel}
          inputLabel={tx('sqm', 'cakeExtras.wakeSlack.input')}
          missing={cakeParamMissing(live?.wakeSlack, live)}
          now={wakeSlackNow(was.wakeSlack, live)}
          error={errors['wakeSlack']}
          onChange={(v) => {
            set('wakeSlack', v);
          }}
        />
        <SwitchField
          id={`${id}-ifbDirect`}
          label={tx('sqm', 'cakeExtras.ifbDirect.label')}
          opt="ifb_direct"
          checked={f.ifbDirect}
          changed={f.ifbDirect !== was.ifbDirect}
          hint={
            <>
              {tx('sqm', 'cakeExtras.ifbDirect.hint')}
              {ifbNow !== undefined && <Note>{ifbNow}</Note>}
            </>
          }
          onChange={(v) => {
            set('ifbDirect', v);
          }}
        />
      </Group>
      <Group title={tx('sqm', 'sheet.group.logging')}>
        <SwitchField
          id={`${id}-debug`}
          label={tx('sqm', 'sheet.debug.label')}
          opt="debug_logging"
          checked={f.debug}
          changed={f.debug !== was.debug}
          hint={tx('sqm', 'sheet.debug.hint')}
          onChange={(v) => {
            set('debug', v);
          }}
        />
        <Row
          id={`${id}-verbosity`}
          label={tx('sqm', 'sheet.verbosity.label')}
          opt="verbosity"
          changed={f.verbosity !== was.verbosity}
        >
          <Pick
            id={`${id}-verbosity`}
            value={f.verbosity}
            options={[{ value: '', label: tx('sqm', 'sheet.verbosity.default') }, ...verbosities]}
            onChange={(v) => {
              set('verbosity', v);
            }}
          />
        </Row>
      </Group>
      <Group title={tx('sqm', 'sheet.group.elsewhere')}>
        <p className="text-sm text-muted-foreground">
          {tx('sqm', 'advancedSheet.cAKEsECNFallbackAndL4SMarkingAre')}{' '}
          <Link {...pageLink('tuning')} className="font-medium text-foreground underline underline-offset-2">
            {tx('sqm', 'advancedSheet.performanceTuning')}
          </Link>
          {tx('sqm', 'advancedSheet.theLimitsTargetsAndECNOptionsLuCI')}
        </p>
      </Group>
    </>
  );
}

// the form keeps sparseAhead and wakeSlack at the top; the Download tab has the one, the Queue tab the other
const tabOf = (key: string): TabId => {
  if (key.startsWith('down.') || key === 'sparseAhead') return 'down';
  if (key.startsWith('up.')) return 'up';
  return key === 'wakeSlack' ? 'queue' : 'line';
};

export function AdvancedSheet({
  data,
  tab: firstTab = 'down',
  rssNote,
  onClose,
  onSubmit,
}: {
  data: AdvancedData;
  /** the tab it opens on */
  tab?: TabId;
  /** why the download's queues don't spread over the CPUs now, when they don't */
  rssNote?: string | undefined;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
}): ReactElement {
  const id = useId();
  // what sch_cake has now, for its own settings: read only while the sheet is open
  const status = useLive(tuningQueries.status());
  const knobs = status.data?.knobs;
  const cakeLive: CakeExtrasLive | undefined =
    knobs === undefined
      ? undefined
      : {
          sparseAhead: knobs.cake_sparse_ahead,
          wakeSlack: knobs.cake_wake_slack,
          ifbDirect: knobs.ifb_direct,
          loaded: knobs.cake_loaded,
        };
  const schema = useMemo(() => advancedFormSchema(data), [data]);
  const [failed, setFailed] = useState<string>();
  const settings = useSettingsForm({
    schema,
    saved: data.form,
    onSave: async (values) => {
      setFailed(await onSubmit(advancedChanges(values, data)));
    },
  });
  const { form } = settings;
  const f = useFormValues(form);
  const submitting = useSelector(form.store, (s) => s.isSubmitting);
  const [tab, setTab] = useState<TabId>(firstTab);
  // the sheet's controls change the form through these, a field at a time
  const setF = (update: (x: AdvancedForm) => AdvancedForm): void => {
    const current = form.store.state.values;
    const next = update(current);
    for (const key of advancedFieldNames) {
      if (!evaluate(current[key], next[key])) form.setFieldValue(key, next[key]);
    }
  };
  const set = <K extends keyof AdvancedForm>(key: K, value: AdvancedForm[K]): void => {
    setF((x) => ({ ...x, [key]: value }));
  };
  const setDir = <K extends keyof DirectionForm>(dir: Direction, key: K, value: DirectionForm[K]): void => {
    setF((x) => ({ ...x, [dir]: { ...x[dir], [key]: value } }));
  };
  // the checks as they stand, shown as they're typed, as before
  const errors = formErrors(schema, f);
  const wrong = new Set(Object.keys(errors).map(tabOf));
  const changes = advancedChanges(f, data);
  const options = changes.reduce(
    (n, c) => n + (c.op === 'set' || c.op === 'add' ? Object.keys(c.values).length : c.op === 'unset' ? c.options.length : 1),
    0,
  );
  const invalid = Object.keys(errors).length > 0;
  // what a save writes in /etc/config/milkflint, which the preview (sqm's queue) doesn't show
  const milkflint = [
    ...(f.whole === data.form.whole ? [] : [tx('sqm', 'sheet.milkflint.whole')]),
    ...(f.multiQueue === data.form.multiQueue ? [] : [tx('sqm', 'sheet.milkflint.multiQueue')]),
    ...(f.sparseAhead === data.form.sparseAhead ? [] : ['milkflint.cake.sparse_ahead']),
    ...(f.wakeSlack === data.form.wakeSlack ? [] : ['milkflint.cake.wake_slack']),
    ...(f.ifbDirect === data.form.ifbDirect ? [] : ['milkflint.cake.ifb_direct']),
  ];
  // only sqm's own options restart Smart Queue; sch_cake's and ifb's own settings go to them as they run
  const restarts = changes.some((c) => c.config === 'sqm');
  const prefix = `${id}-sqm`;

  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent aria-describedby={`${id}-desc`} className="sm:max-w-2xl">
        <div className="px-6 pt-4">
          <SheetTitle className="pr-8">{tx('sqm', 'sheet.title')}</SheetTitle>
          <SheetDescription id={`${id}-desc`} className="mt-0.5">
            <T ns="sqm" k="sheet.description" values={{ device: data.device }} />
          </SheetDescription>
        </div>
        <Tabs
          label={tx('sqm', 'sheet.tabs')}
          prefix={prefix}
          className="mt-3 px-6"
          value={tab}
          onChange={setTab}
          items={tabs.map((t) => ({
            id: t.id,
            label: (
              <span className="flex items-center gap-1.5">
                <t.icon className="size-3.5" aria-hidden />
                {t.label}
                {wrong.has(t.id) && (
                  <span className="size-1.5 rounded-full bg-destructive" role="img" aria-label={tx('sqm', 'sheet.tabProblem')} />
                )}
              </span>
            ),
          }))}
        />
        <div className="flex-1 overflow-y-auto">
          {(['down', 'up'] as const).map((dir) => (
            <TabPanel key={dir} prefix={prefix} id={dir} value={tab} className="flex flex-col gap-5 px-6 py-5">
              <DirectionTab
                id={id}
                dir={dir}
                f={f}
                data={data}
                errors={errors}
                rssNote={rssNote}
                cakeLive={cakeLive}
                setDir={setDir}
                set={set}
              />
            </TabPanel>
          ))}
          <TabPanel prefix={prefix} id="line" value={tab} className="flex flex-col gap-5 px-6 py-5">
            <LineTab id={id} f={f} data={data} errors={errors} set={set} setF={setF} />
          </TabPanel>
          <TabPanel prefix={prefix} id="queue" value={tab} className="flex flex-col gap-5 px-6 py-5">
            <QueueTab id={id} f={f} data={data} live={cakeLive} errors={errors} set={set} />
          </TabPanel>
          <div className="flex flex-col gap-2 border-t px-6 py-5">
            <UciPreview config="sqm" type="queue" original={data.queue} changes={changes} />
            {milkflint.length > 0 && (
              <p className="text-xs text-muted-foreground">
                {tx('sqm', 'advancedSheet.andIn')} <span className="font-mono">{'/etc/config/milkflint'}</span>:{' '}
                {milkflint.join('; ')}.
              </p>
            )}
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 border-t px-6 py-3">
          {failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
          <p className="text-xs text-muted-foreground" hidden={failed !== undefined}>
            {invalid
              ? tx('sqm', 'sheet.footer.invalid')
              : options === 0
                ? tx('sqm', 'sheet.footer.none')
                : tx('sqm', 'advancedSheet.optionToChange', {
                    count: options,
                    restart: restarts ? tx('sqm', 'advancedSheet.smartQueueRestartsForAMoment') : '',
                  })}
          </p>
          <div className="ml-auto flex gap-2">
            <Button variant="ghost" onClick={onClose}>
              {tx('common', 'cancel')}
            </Button>
            <Button disabled={invalid || submitting || changes.length === 0} onClick={settings.save}>
              {tx('common', 'saveApply')}
            </Button>
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}
