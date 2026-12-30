import { tx } from '@/i18n/core';
// NAT rules (fw4 nat sections): which address traffic leaves with, as a
// table, and the dialog that edits one. Zones that share the router's
// address (masquerading) need none; these are the exceptions.
import { MonitorIcon, PlusIcon, SquarePenIcon, Trash2Icon } from 'lucide-react';
import { type ReactElement, useMemo } from 'react';
import { type Column, DataTable } from '@/components/data-table';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { cn } from '@/lib/utils';
import type { Counters, FirewallData } from './api';
import { type Actions, hitsText, rowClick } from './forms';
import { natChanges, type NatForm, natFormOf, natFormSchema, natProto, type NatTarget } from './nat-form';
import { enabledChange, type Family, type NatRule, zoneTitle } from './model';
import { DialogField, Segmented } from './parts';
import { UciPreview } from './sheet-parts';
import { GroupHeader, HeaderButton, OffBadge, OnSwitch, RowButton, Who } from './table-parts';
import { useOpenedSection } from './use-opened-section';
import { EditorSheet } from '@/components/editor-sheet';

export function NatSheet({
  nat,
  data,
  onClose,
  onSubmit,
  onDelete,
}: {
  nat: NatRule | undefined;
  data: FirewallData;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (c: Change[]) => Promise<string | undefined>;
  /** asks first, then deletes the rule (an existing one only) */
  onDelete?: (() => void) | undefined;
}): ReactElement {
  const { section, last, gone } = useOpenedSection(nat?.section, data.sections);
  const saved = useMemo(() => natFormOf(nat, data.cfg), [nat, data.cfg]);
  const opened = nat === undefined ? undefined : { saved, section };
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({ schema: natFormSchema, saved, submit: (v) => onSubmit(natChanges(v, opened)) });
  const { form } = settings;
  const ports = f.proto !== 'all';
  const e: Partial<Record<keyof NatForm, string>> = formErrors(natFormSchema, f);
  const changes = natChanges(f, opened);
  const problem = gone ?? failed;

  return (
    <EditorSheet
      title={nat === undefined ? tx('firewall', 'nat.sheet.new') : (nat.name ?? tx('firewall', 'nat.sheet.edit'))}
      description={tx('firewall', 'nat.sheet.description')}
      onClose={onClose}
      status={
        <>
          {nat !== undefined && onDelete !== undefined && (
            <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onDelete}>
              <Trash2Icon /> {tx('firewall', 'delete.action')}
            </Button>
          )}
          {problem !== undefined && <p className="text-xs font-medium text-destructive">{problem}</p>}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('firewall', 'confirm.cancel')}
          </Button>
          <Button disabled={Object.keys(e).length > 0 || changes.length === 0 || submitting} onClick={settings.save}>
            {tx('firewall', 'nat.sheet.save')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        <DialogField id="nat-name" label={tx('firewall', 'sheet.name.label')} error={f.name === '' ? undefined : e.name}>
          <Input
            id="nat-name"
            value={f.name}
            onChange={(ev) => {
              form.setFieldValue('name', ev.target.value);
            }}
          />
        </DialogField>
        <div className="grid gap-1.5">
          <span className="text-sm font-medium">{tx('firewall', 'rules.column.action')}</span>
          <Segmented<NatTarget>
            label={tx('firewall', 'rules.column.action')}
            value={f.target}
            onChange={(v) => {
              form.setFieldValue('target', v);
            }}
            options={[
              { value: 'SNAT', label: tx('firewall', 'nat.action.snat') },
              { value: 'MASQUERADE', label: tx('firewall', 'nat.action.masquerade') },
              { value: 'ACCEPT', label: tx('firewall', 'nat.action.none') },
            ]}
          />
        </div>
        <div className="grid gap-3 sm:grid-cols-2">
          <DialogField id="nat-zone" label={tx('firewall', 'nat.field.zone')}>
            <Select
              value={f.src}
              onValueChange={(v) => {
                form.setFieldValue('src', v);
              }}
            >
              <SelectTrigger id="nat-zone">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {data.cfg.zones.map((z) => (
                  <SelectItem key={z.name} value={z.name}>
                    {zoneTitle(z.name, data.cfg)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </DialogField>
          <DialogField id="nat-proto" label={tx('firewall', 'sheet.proto.label')}>
            <Select
              value={f.proto}
              onValueChange={(v) => {
                form.setFieldValue('proto', natProto(v.split(' ')));
              }}
            >
              <SelectTrigger id="nat-proto">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="all">{tx('firewall', 'nat.proto.all')}</SelectItem>
                <SelectItem value="tcp udp">{tx('firewall', 'nat.proto.tcpUdp')}</SelectItem>
                <SelectItem value="tcp">TCP</SelectItem>
                <SelectItem value="udp">UDP</SelectItem>
              </SelectContent>
            </Select>
          </DialogField>
          <DialogField
            id="nat-src-ip"
            label={tx('firewall', 'nat.field.srcIp')}
            hint={tx('firewall', 'nat.field.addressHint')}
            error={e.srcIp}
          >
            <Input
              id="nat-src-ip"
              className="font-mono"
              value={f.srcIp}
              placeholder={tx('firewall', 'nat.field.any')}
              onChange={(ev) => {
                form.setFieldValue('srcIp', ev.target.value);
              }}
            />
          </DialogField>
          <DialogField
            id="nat-dest-ip"
            label={tx('firewall', 'nat.field.destIp')}
            hint={tx('firewall', 'nat.field.addressHint')}
            error={e.destIp}
          >
            <Input
              id="nat-dest-ip"
              className="font-mono"
              value={f.destIp}
              placeholder={tx('firewall', 'nat.field.any')}
              onChange={(ev) => {
                form.setFieldValue('destIp', ev.target.value);
              }}
            />
          </DialogField>
          {ports && (
            <DialogField
              id="nat-port"
              label={tx('firewall', 'nat.field.destPort')}
              hint={tx('firewall', 'nat.field.portHint')}
              error={e.destPort}
            >
              <Input
                id="nat-port"
                className="tabular"
                value={f.destPort}
                placeholder={tx('firewall', 'nat.field.any')}
                onChange={(ev) => {
                  form.setFieldValue('destPort', ev.target.value.trim());
                }}
              />
            </DialogField>
          )}
        </div>
        {f.target === 'SNAT' && (
          <div className="grid gap-3 sm:grid-cols-2">
            <DialogField
              id="nat-snat-ip"
              label={tx('firewall', 'nat.field.snatIp')}
              error={f.snatIp === '' ? undefined : e.snatIp}
            >
              <Input
                id="nat-snat-ip"
                className="font-mono"
                value={f.snatIp}
                onChange={(ev) => {
                  form.setFieldValue('snatIp', ev.target.value.trim());
                }}
              />
            </DialogField>
            {ports && (
              <DialogField
                id="nat-snat-port"
                label={tx('firewall', 'nat.field.snatPort')}
                hint={tx('firewall', 'nat.field.snatPortHint')}
                error={e.snatPort}
              >
                <Input
                  id="nat-snat-port"
                  className="tabular"
                  value={f.snatPort}
                  onChange={(ev) => {
                    form.setFieldValue('snatPort', ev.target.value.trim());
                  }}
                />
              </DialogField>
            )}
          </div>
        )}
        <div className="grid gap-1.5">
          <span className="text-sm font-medium">{tx('firewall', 'nat.field.family')}</span>
          <Segmented<Family>
            label={tx('firewall', 'nat.field.family')}
            value={f.family}
            onChange={(v) => {
              form.setFieldValue('family', v);
            }}
            options={[
              { value: 'ipv4', label: 'IPv4' },
              { value: 'ipv6', label: 'IPv6' },
              { value: 'any', label: tx('firewall', 'nat.family.both') },
            ]}
          />
        </div>
      </div>
      <div className="border-t px-6 py-5">
        <UciPreview type="nat" original={last} changes={changes} />
      </div>
    </EditorSheet>
  );
}

const natLabels: Record<string, string> = {
  MASQUERADE: 'masquerade',
  SNAT: 'snat',
  get ACCEPT(): string {
    return tx('firewall', 'nat.badge.none');
  },
};

/** Where a NAT rule's traffic goes: addresses and the port in mono, "anywhere" in words. */
function To({ r }: { r: NatRule }): ReactElement {
  const port = r.destPort === undefined ? '' : `:${r.destPort}`;
  if (r.destIp.length > 0) return <span className="font-mono">{`${r.destIp.join(' ')}${port}`}</span>;
  return (
    <>
      {tx('firewall', 'zone.phrase.anySrc')}
      {port !== '' && <span className="font-mono">{port}</span>}
    </>
  );
}

/** The address a NAT rule sends traffic from: in mono when the rule names one. */
function SentAs({ r }: { r: NatRule }): ReactElement {
  if (r.target === 'SNAT')
    return <span className="font-mono">{`${r.snatIp ?? '?'}${r.snatPort === undefined ? '' : `:${r.snatPort}`}`}</span>;
  return <>{r.target === 'MASQUERADE' ? tx('firewall', 'nat.sentAs.router') : tx('firewall', 'nat.sentAs.own')}</>;
}

function natColumns(data: FirewallData, counters: Counters | undefined, actions: Actions): Column<NatRule>[] {
  return [
    {
      label: tx('firewall', 'sheet.name.label'),
      className: 'max-w-48',
      cell: (r) => (
        <span className="flex items-center gap-2">
          <span className={cn('truncate font-medium', r.enabled && 'text-foreground')}>{r.name ?? r.label}</span>
          {!r.enabled && <OffBadge />}
        </span>
      ),
    },
    { label: tx('firewall', 'nat.column.zone'), cell: (r) => <span className="font-mono text-xs">{r.src ?? '—'}</span> },
    {
      label: tx('firewall', 'table.from'),
      cell: (r) =>
        r.srcIp.length === 0 ? (
          <span className="text-muted-foreground">{tx('firewall', 'nat.from.anyone')}</span>
        ) : (
          <Who icon={MonitorIcon} mono={r.srcIp.some((ip) => !data.names.byIp.has(ip))}>
            {r.srcIp.map((ip) => data.names.byIp.get(ip) ?? ip).join(' ')}
          </Who>
        ),
    },
    { label: tx('firewall', 'sheet.path.toLabel'), className: 'text-xs', cell: (r) => <To r={r} /> },
    {
      label: tx('firewall', 'nat.column.proto'),
      className: 'text-xs',
      cell: (r) => (r.proto.includes('all') ? tx('firewall', 'rules.any') : r.proto.join('/')),
    },
    { label: tx('firewall', 'rules.column.action'), cell: (r) => <Verdict r={r} /> },
    { label: tx('firewall', 'nat.column.sentAs'), className: 'text-xs', cell: (r) => <SentAs r={r} /> },
    {
      label: tx('firewall', 'rules.column.hits'),
      className: 'text-right text-xs tabular',
      cell: (r) => hitsText(counters?.nat.get(r.label)),
    },
    { label: tx('firewall', 'rules.column.on'), className: 'w-14', cell: (r) => <Toggle r={r} actions={actions} /> },
    {
      label: tx('firewall', 'rules.column.edit'),
      className: 'w-12 py-1 text-right',
      hidden: true,
      cell: (r) => <Edit r={r} actions={actions} />,
    },
  ];
}

function Verdict({ r }: { r: NatRule }): ReactElement {
  return (
    <Badge variant="secondary" className="font-normal">
      {natLabels[r.target] ?? r.target.toLowerCase()}
    </Badge>
  );
}

function Toggle({ r, actions }: { r: NatRule; actions: Actions }): ReactElement {
  return (
    <OnSwitch
      on={r.enabled}
      name={r.name ?? r.label}
      disabled={actions.applying}
      onToggle={() => {
        actions.apply([enabledChange(r.section, !r.enabled)]);
      }}
    />
  );
}

function Edit({ r, actions }: { r: NatRule; actions: Actions }): ReactElement {
  return (
    <RowButton
      label={tx('firewall', 'nat.edit', { value: r.name ?? r.label })}
      icon={SquarePenIcon}
      disabled={actions.applying}
      onClick={() => {
        actions.editNat(r);
      }}
    />
  );
}

/** A NAT rule's card on a phone or in a narrow window. */
function NatCard({ r, data, actions }: { r: NatRule; data: FirewallData; actions: Actions }): ReactElement {
  return (
    <div className="flex flex-col gap-1.5 px-4 py-3">
      <span className="flex items-center justify-between gap-2 text-sm">
        <span className="flex min-w-0 items-center gap-2">
          <span className="truncate font-medium">{r.name ?? r.label}</span>
          {!r.enabled && <OffBadge />}
        </span>
        <Verdict r={r} />
      </span>
      <span className="text-xs break-words text-muted-foreground">
        {r.srcIp.length === 0 ? tx('firewall', 'nat.from.anyone') : <span className="font-mono">{r.srcIp.join(' ')}</span>} →{' '}
        <To r={r} /> {tx('firewall', 'nat.via')} {zoneTitle(r.src ?? '', data.cfg)}
        {tx('firewall', 'nat.sentAs')} <SentAs r={r} />
      </span>
      <span className="flex items-center justify-between gap-2">
        <span className="flex items-center gap-2 text-xs text-muted-foreground">
          <Toggle r={r} actions={actions} />
          {r.enabled ? tx('firewall', 'rules.column.on') : tx('firewall', 'table.off')}
        </span>
        <Edit r={r} actions={actions} />
      </span>
    </div>
  );
}

export function NatTable({
  data,
  counters,
  actions,
}: {
  data: FirewallData;
  counters: Counters | undefined;
  actions: Actions;
}): ReactElement {
  const columns = useMemo(() => natColumns(data, counters, actions), [data, counters, actions]);
  const nats = data.cfg.nats;
  const masq = data.cfg.zones.filter((z) => z.masq).map((z) => z.name);
  const empty =
    masq.length === 0
      ? tx('firewall', 'nat.noneWhichCoversOrdinaryUse', { value: tx('firewall', 'nat.noZoneSharesTheRoutersAddress') })
      : tx('firewall', 'nat.empty.masq', { zones: masq.join(', '), count: masq.length });
  // Keep the action in view without a table of empty columns.
  const header = (
    <GroupHeader
      title={<span className="font-medium">{tx('firewall', 'nat.title')}</span>}
      size={tx('firewall', 'rules.chain.size', { count: nats.length })}
      action={
        <HeaderButton
          disabled={actions.applying}
          onClick={() => {
            actions.editNat(undefined);
          }}
        >
          <PlusIcon /> {tx('firewall', 'nat.add')}
        </HeaderButton>
      }
    />
  );
  if (nats.length === 0)
    return (
      <section className="grid gap-1 rounded-xl border bg-card px-4 py-3 text-sm shadow-xs">
        {header}
        <p className="text-muted-foreground">{empty}</p>
      </section>
    );
  return (
    <DataTable
      label={tx('firewall', 'nat.title')}
      columns={columns}
      groups={[{ key: 'all', header, rows: nats, empty }]}
      rowKey={(r) => r.section}
      empty={empty}
      wide="lg"
      card={(r) => <NatCard r={r} data={data} actions={actions} />}
      rowProps={(r) => ({
        onClick: rowClick(() => {
          if (!actions.applying) actions.editNat(r);
        }),
        className: cn(!actions.applying && 'cursor-pointer', !r.enabled && 'text-muted-foreground'),
      })}
    />
  );
}
