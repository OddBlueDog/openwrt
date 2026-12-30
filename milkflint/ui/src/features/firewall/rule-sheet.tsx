import { tx } from '@/i18n/core';
// The traffic rule editor: a side sheet in three tabs (what it matches, what
// it does, when), each field with the UCI option it sets, values as chips,
// conditions that include or exclude ("!" in fw4), and the section as it
// will be in /etc/config/firewall before saving. Options it doesn't show
// stay as they are.
import {
  CalendarClockIcon,
  MoveRightIcon,
  PlusIcon,
  RouteIcon,
  ShieldIcon,
  ShieldCheckIcon,
  ShieldXIcon,
  ShieldBanIcon,
  Trash2Icon,
  TriangleAlertIcon,
  XIcon,
} from 'lucide-react';
import { type KeyboardEvent, type ReactElement, useId, useMemo, useRef, useState } from 'react';
import { ChoiceCards } from '@/components/page-kit';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { cn } from '@/lib/utils';
import type { FirewallData } from './api';
import type { RulePreset } from './forms';
import { builtInRule, protoNames, protoText, type Rule, ruleVerb, scheduleTime, verdictLabel, wanZone, zoneTitle } from './model';
import {
  ANY,
  type CondKey,
  type Cond,
  conditions,
  type Errors,
  formOf,
  opensEverything,
  previewSchedule,
  ROUTER,
  ruleChanges,
  ruleFormSchema,
} from './rule-form';
import { ScheduleFields, Segmented, SwitchRow } from './parts';
import { FieldLabel, Opt, UciPreview } from './sheet-parts';
import { Path, ZoneIcon } from './table-parts';
import { ActionDiagram, RuleHours } from './rule-visuals';
import { useOpenedSection } from './use-opened-section';

const ENABLED_OPTION = 'enabled';
const SCHEDULE_OPTIONS = 'start_time · stop_time · weekdays';
const EXAMPLE_RULE = 'Allow-WireGuard';

const icmpTypes = [
  'echo-request',
  'echo-reply',
  'destination-unreachable',
  'packet-too-big',
  'time-exceeded',
  'parameter-problem',
  'router-solicitation',
  'router-advertisement',
  'neighbour-solicitation',
  'neighbour-advertisement',
];
const protocols = ['tcp', 'udp', 'icmp', 'all', 'esp', 'ah', 'gre', 'igmp', 'sctp'];

/** Values as chips: Enter, a space or a comma adds what's typed, Backspace in an empty box takes the last off. */
function TokenInput({
  id,
  values,
  onChange,
  placeholder,
  check,
  suggestions = [],
}: {
  id: string;
  values: readonly string[];
  onChange: (values: string[]) => void;
  placeholder: string;
  check?: (v: string) => boolean;
  suggestions?: readonly { value: string; label?: string }[];
}): ReactElement {
  const [text, setText] = useState('');
  const add = (tokens: readonly string[]): void => {
    const fresh = [...new Set(tokens.map((x) => x.trim()).filter((x) => x !== '' && !values.includes(x)))];
    if (fresh.length > 0) onChange([...values, ...fresh]);
  };
  const commit = (): void => {
    add(text.split(/[\s,]+/));
    setText('');
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>): void => {
    if (e.key === 'Enter' || e.key === ',' || e.key === ' ') {
      if (text.trim() !== '') {
        e.preventDefault();
        commit();
      } else if (e.key !== 'Enter') {
        e.preventDefault();
      }
    } else if (e.key === 'Backspace' && text === '' && values.length > 0) {
      onChange(values.slice(0, -1));
    }
  };
  return (
    <div className="flex min-h-9 flex-wrap items-center gap-1.5 rounded-md border border-input bg-card px-2 py-1 shadow-xs focus-within:border-ring focus-within:ring-[3px] focus-within:ring-ring/30">
      {values.map((v) => {
        const bad = check !== undefined && !check(v);
        return (
          <span
            key={v}
            className={cn(
              'rounded inline-flex items-center gap-1 border bg-muted px-1.5 py-0.5 font-mono text-xs',
              bad && 'border-destructive/50 bg-destructive/10 text-destructive',
            )}
          >
            {v}
            <button
              type="button"
              aria-label={tx('firewall', 'ruleSheet.remove', { v })}
              className="text-muted-foreground hover:text-foreground"
              onClick={() => {
                onChange(values.filter((x) => x !== v));
              }}
            >
              <XIcon className="size-3" />
            </button>
          </span>
        );
      })}
      <input
        id={id}
        list={suggestions.length > 0 ? `${id}-list` : undefined}
        className="h-7 min-w-28 flex-1 bg-transparent font-mono text-sm outline-none placeholder:font-sans placeholder:text-muted-foreground"
        value={text}
        placeholder={values.length === 0 ? placeholder : tx('firewall', 'sheet.token.add')}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => {
          // a separator typed or pasted ends the values before it; what follows is still being typed
          const parts = e.target.value.split(/[\s,]+/);
          const rest = parts.pop() ?? '';
          add(parts);
          setText(rest);
        }}
        onKeyDown={onKeyDown}
        onBlur={commit}
      />
      {suggestions.length > 0 && (
        <datalist id={`${id}-list`}>
          {suggestions.map((s) => (
            <option key={s.value} value={s.value}>
              {s.label}
            </option>
          ))}
        </datalist>
      )}
    </div>
  );
}

function PathSelect({
  id,
  value,
  onChange,
  options,
  label,
  opt,
}: {
  id: string;
  value: string;
  onChange: (v: string) => void;
  options: readonly { value: string; label: string }[];
  label: string;
  opt: string;
}): ReactElement {
  const title = options.find((o) => o.value === value)?.label ?? value;
  const showName = (name: string, text: string) => name !== ROUTER && name !== ANY && name !== text;
  return (
    <div className="grid min-w-0 gap-1.5">
      <FieldLabel htmlFor={id} label={label} opt={opt} />
      <Select value={value} onValueChange={onChange}>
        <SelectTrigger
          id={id}
          aria-label={label}
          title={title}
          className="h-14 gap-1 px-2 *:data-[slot=select-value]:flex-1 sm:gap-2 sm:px-3"
        >
          <span className="hidden size-8 shrink-0 items-center justify-center rounded-lg bg-muted sm:flex">
            <ZoneIcon name={value === ROUTER ? '' : value} />
          </span>
          <SelectValue>
            <span className="block truncate text-left font-medium">{title}</span>{' '}
            {showName(value, title) && (
              <span className="block truncate text-left font-mono text-xs text-muted-foreground">{value}</span>
            )}
          </SelectValue>
        </SelectTrigger>
        <SelectContent>
          {options.map((o) => (
            <SelectItem key={o.value} value={o.value} textValue={o.value === ROUTER || o.value === ANY ? o.label : o.value}>
              {o.label}{' '}
              {showName(o.value, o.label) && <span className="ml-2 font-mono text-xs text-muted-foreground">{o.value}</span>}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );
}

const verdicts = [
  { target: 'ACCEPT', icon: ShieldCheckIcon, hint: 'sheet.action.accept' },
  { target: 'REJECT', icon: ShieldXIcon, hint: 'sheet.action.reject' },
  { target: 'DROP', icon: ShieldBanIcon, hint: 'sheet.action.drop' },
] as const;

type TabId = 'traffic' | 'action' | 'schedule';

const tabOf: Record<keyof Errors, TabId> = {
  name: 'traffic',
  path: 'traffic',
  proto: 'traffic',
  open: 'traffic',
  dest_port: 'traffic',
  src_port: 'traffic',
  src_ip: 'traffic',
  dest_ip: 'traffic',
  src_mac: 'traffic',
  icmp_type: 'traffic',
  limit: 'action',
  log: 'action',
  schedule: 'schedule',
};

/** Services people open on the router itself. */
const routerServices: readonly { label: string; name: string; proto: string; port: string }[] = [
  { label: 'WireGuard', name: 'Allow-WireGuard', proto: 'udp', port: '51820' },
  { label: 'OpenVPN', name: 'Allow-OpenVPN', proto: 'udp', port: '1194' },
  { label: 'Tailscale', name: 'Allow-Tailscale', proto: 'udp', port: '41641' },
];

export function RuleSheet({
  rule,
  preset,
  data,
  onClose,
  onSubmit,
  onDelete,
}: {
  rule: Rule | undefined;
  preset: RulePreset | undefined;
  data: FirewallData;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  /** asks first, then deletes the rule (an existing one only) */
  onDelete?: (() => void) | undefined;
}): ReactElement {
  const id = useId();
  const { section, last, gone } = useOpenedSection(rule?.section, data.sections);
  const schema = useMemo(() => ruleFormSchema(data.cfg), [data.cfg]);
  const wan = wanZone(data.cfg)?.name;
  const standardRule = rule === undefined ? undefined : builtInRule(rule);
  const saved = useMemo(() => formOf(rule, last, preset, wan), [rule, last, preset, wan]);
  const opened = rule === undefined ? undefined : { saved, section };
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({ schema, saved, submit: (v) => onSubmit(ruleChanges(v, opened)) });
  const { form } = settings;
  const [tab, setTab] = useState<TabId>('traffic');
  const body = useRef<HTMLDivElement>(null);
  const [adding, setAdding] = useState(false);
  const setCond = (key: CondKey, value: Cond | undefined): void => {
    const conds: Partial<Record<CondKey, Cond>> = Object.fromEntries(
      Object.entries(form.getFieldValue('conds')).filter(([k]) => k !== key),
    );
    if (value !== undefined) conds[key] = value;
    form.setFieldValue('conds', conds);
  };
  const errors: Errors = formErrors(schema, f);
  const open = opensEverything(f, data.cfg);
  const wrong = new Set(Object.keys(errors).map((k) => tabOf[k as keyof Errors]));
  const changes = ruleChanges(f, opened);
  const problem = gone ?? failed;
  const verdict = verdicts.find((v) => v.target === f.target);
  const activeVerdict = f.enabled ? verdict : undefined;
  const traffic = protoText(f.proto.length === 0 ? ['tcp', 'udp'] : protoNames(f.proto));
  const ports = f.conds.dest_port?.include.join(', ') ?? '';
  const schedule = previewSchedule(f, saved, rule?.schedule);
  const tabs = [
    {
      id: 'traffic',
      label: 'rules.column.traffic',
      icon: RouteIcon,
      tone: 'bg-info-subtle text-info',
      text: ports === '' ? traffic : `${traffic} · ${ports}`,
    },
    {
      id: 'action',
      label: 'rules.column.action',
      icon: activeVerdict?.icon ?? ShieldIcon,
      tone:
        activeVerdict === undefined
          ? 'bg-muted text-muted-foreground'
          : activeVerdict.target === 'ACCEPT'
            ? 'bg-success-subtle text-success'
            : 'bg-destructive-subtle text-destructive',
      text: f.enabled ? verdictLabel(f.target) : tx('firewall', 'table.off'),
    },
    {
      id: 'schedule',
      label: 'sheet.when.label',
      icon: CalendarClockIcon,
      tone: 'bg-primary-subtle text-primary',
      text:
        schedule === undefined
          ? tx('firewall', 'sheet.when.always')
          : errors.schedule === undefined
            ? scheduleTime(schedule)
            : tx('firewall', 'sheet.when.times'),
    },
  ] as const;
  const title = (value: string) =>
    value === ROUTER
      ? tx('firewall', 'rules.chain.router')
      : value === ANY
        ? tx('firewall', 'rules.chain.anyZone')
        : zoneTitle(value, data.cfg);
  const zones = data.cfg.zones.map((z) => ({ value: z.name, label: title(z.name) }));
  const srcOptions = [...zones, { value: ANY, label: title(ANY) }, { value: ROUTER, label: title(ROUTER) }];
  const destOptions = [{ value: ROUTER, label: title(ROUTER) }, ...zones, { value: ANY, label: title(ANY) }];
  const unused = conditions.filter((c) => f.conds[c.key] === undefined);
  const deviceSuggestions = data.devices.map((d) => ({ value: d.mac, label: d.name ?? d.ip ?? d.mac }));

  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent aria-describedby={`${id}-desc`}>
        <div className="px-4 pt-4 sm:px-6">
          <SheetTitle className="pr-8">
            {rule === undefined ? tx('firewall', 'sheet.newRule') : (rule.name ?? rule.label)}
          </SheetTitle>
          <SheetDescription id={`${id}-desc`} className="mt-1 flex flex-wrap items-center gap-x-1.5 pr-6 text-xs wrap-anywhere">
            {standardRule?.description() ?? <Path from={title(f.src)} to={title(f.dest)} />}
          </SheetDescription>
          <Tabs
            prefix={id}
            label={tx('firewall', 'rules.column.rule')}
            className="mt-4"
            value={tab}
            onChange={(next) => {
              if (next !== tab) body.current?.scrollTo({ top: 0, behavior: 'instant' });
              setTab(next);
            }}
            items={tabs.map((item) => ({
              id: item.id,
              summary: {
                icon: (
                  <span
                    aria-hidden
                    className={cn('flex size-7 shrink-0 items-center justify-center rounded-lg sm:size-8', item.tone)}
                  >
                    <item.icon className="size-4 sm:size-[1.125rem]" />
                  </span>
                ),
                text: item.text,
              },
              label: (
                <span>
                  {tx('firewall', item.label)}
                  {wrong.has(item.id) && (
                    <span className="absolute top-2 right-2 size-1.5 rounded-full bg-destructive">
                      <span className="sr-only">{tx('firewall', 'sheet.tabs.problem')}</span>
                    </span>
                  )}
                </span>
              ),
            }))}
          />
        </div>
        <div ref={body} className="flex-1 overflow-y-auto">
          <div className="flex flex-col gap-5 px-4 py-5 sm:px-6">
            <TabPanel prefix={id} id="traffic" value={tab}>
              <div className="flex flex-col gap-5">
                <h3 className="sr-only">{tx('firewall', 'sheet.match.title')}</h3>
                <div className="grid gap-1.5">
                  <FieldLabel htmlFor={`${id}-name`} label={tx('firewall', 'sheet.name.label')} opt="name" />
                  <Input
                    id={`${id}-name`}
                    value={f.name}
                    placeholder={EXAMPLE_RULE}
                    aria-invalid={f.name !== '' && errors.name !== undefined}
                    onChange={(e) => {
                      form.setFieldValue('name', e.target.value);
                    }}
                  />
                  {f.name !== '' && errors.name !== undefined && <p className="text-xs text-destructive">{errors.name}</p>}
                </div>
                {rule === undefined && f.src === wan && f.dest === ROUTER && (
                  <div
                    className="-mt-2 flex flex-wrap items-center gap-1.5"
                    role="group"
                    aria-label={tx('firewall', 'sheet.services.label')}
                  >
                    <span className="mr-1 hidden text-xs text-muted-foreground sm:inline">
                      {tx('firewall', 'sheet.services.label')}
                    </span>
                    {routerServices.map((s) => (
                      <button
                        key={s.label}
                        type="button"
                        onClick={() => {
                          form.setFieldValue('name', s.name);
                          form.setFieldValue('proto', [s.proto]);
                          form.setFieldValue('conds', {
                            ...form.getFieldValue('conds'),
                            dest_port: { include: [s.port], exclude: [], excluding: false },
                          });
                        }}
                        className="min-h-8 cursor-pointer rounded-md border bg-card px-2.5 py-1 text-xs font-medium hover:border-primary/50 hover:text-foreground hover:text-primary"
                      >
                        {s.label}
                      </button>
                    ))}
                  </div>
                )}
                <div className="grid gap-1.5">
                  <div
                    role="group"
                    aria-label={tx('firewall', 'sheet.path.label')}
                    className="grid grid-cols-[1fr_auto_1fr] items-end gap-2 sm:gap-3"
                  >
                    <PathSelect
                      id={`${id}-src`}
                      opt="src"
                      label={tx('firewall', 'table.from')}
                      value={f.src}
                      options={srcOptions}
                      onChange={(v) => {
                        form.setFieldValue('src', v);
                      }}
                    />
                    <MoveRightIcon className="mb-4 size-6 text-muted-foreground" aria-hidden />
                    <PathSelect
                      id={`${id}-dest`}
                      opt="dest"
                      label={tx('firewall', 'sheet.path.toLabel')}
                      value={f.dest}
                      options={destOptions}
                      onChange={(v) => {
                        form.setFieldValue('dest', v);
                      }}
                    />
                  </div>
                  {errors.path !== undefined && <p className="text-xs text-destructive">{errors.path}</p>}
                </div>
                <div className="grid gap-1.5">
                  <FieldLabel htmlFor={`${id}-proto`} label={tx('firewall', 'sheet.proto.label')} opt="proto" />
                  <TokenInput
                    id={`${id}-proto`}
                    values={f.proto}
                    onChange={(v) => {
                      form.setFieldValue(
                        'proto',
                        v.map((p) => p.toLowerCase()),
                      );
                    }}
                    placeholder={tx('firewall', 'sheet.proto.placeholder')}
                    check={(p) => /^[a-z0-9-]+$/.test(p)}
                    suggestions={protocols.map((p) => ({ value: p }))}
                  />
                  {errors.proto !== undefined && <p className="text-xs text-destructive">{errors.proto}</p>}
                </div>
                <div className="grid gap-1.5">
                  <FieldLabel label={tx('firewall', 'sheet.family.label')} opt="family" />
                  <Segmented
                    label={tx('firewall', 'sheet.family.label')}
                    value={f.family}
                    onChange={(v) => {
                      form.setFieldValue('family', v);
                    }}
                    options={[
                      { value: 'any', label: tx('firewall', 'sheet.family.any') },
                      { value: 'ipv4', label: tx('firewall', 'sheet.family.ipv4') },
                      { value: 'ipv6', label: tx('firewall', 'sheet.family.ipv6') },
                    ]}
                  />
                </div>
                <div className="flex flex-col gap-3 border-t pt-5">
                  <div>
                    <h3 className="text-sm font-semibold">{tx('firewall', 'sheet.conditions.title')}</h3>
                    <p className="text-xs text-muted-foreground">{tx('firewall', 'sheet.conditions.hint')}</p>
                  </div>
                  {conditions
                    .filter((c) => f.conds[c.key] !== undefined)
                    .map((c) => {
                      const v = f.conds[c.key] ?? { include: [], exclude: [], excluding: false };
                      return (
                        <div key={c.key} className="flex flex-col gap-2 rounded-lg border bg-muted/30 p-3">
                          <div className="flex items-center justify-between">
                            <FieldLabel label={c.label} opt={c.key} />
                            <Button
                              variant="ghost"
                              size="icon"
                              className="size-7"
                              aria-label={tx('firewall', 'ruleSheet.remove2', { label: c.label })}
                              onClick={() => {
                                setCond(c.key, undefined);
                              }}
                            >
                              <XIcon />
                            </Button>
                          </div>
                          <label htmlFor={`${id}-${c.key}`} className="text-xs text-muted-foreground">
                            {tx('firewall', 'sheet.cond.include')}
                          </label>
                          <TokenInput
                            id={`${id}-${c.key}`}
                            values={v.include}
                            placeholder={c.placeholder}
                            check={c.check}
                            suggestions={
                              c.key === 'src_mac'
                                ? deviceSuggestions
                                : c.key === 'icmp_type'
                                  ? icmpTypes.map((t) => ({ value: t }))
                                  : []
                            }
                            onChange={(include) => {
                              setCond(c.key, { ...v, include });
                            }}
                          />
                          {v.excluding ? (
                            <>
                              <label htmlFor={`${id}-${c.key}-not`} className="text-xs text-muted-foreground">
                                {tx('firewall', 'ruleSheet.excludeFw4s')} <span className="font-mono">!</span>)
                              </label>
                              <TokenInput
                                id={`${id}-${c.key}-not`}
                                values={v.exclude}
                                placeholder={c.placeholder}
                                check={c.check}
                                onChange={(exclude) => {
                                  setCond(c.key, { ...v, exclude });
                                }}
                              />
                            </>
                          ) : (
                            <button
                              type="button"
                              className="flex w-fit items-center gap-1 text-xs font-medium link"
                              onClick={() => {
                                setCond(c.key, { ...v, excluding: true });
                              }}
                            >
                              <PlusIcon className="size-3.5" /> {tx('firewall', 'sheet.cond.excludeSome')}
                            </button>
                          )}
                          {errors[c.key] !== undefined && <p className="text-xs text-destructive">{errors[c.key]}</p>}
                        </div>
                      );
                    })}
                  {unused.length > 0 &&
                    (adding ? (
                      <div className="flex flex-wrap gap-1.5" role="group" aria-label={tx('firewall', 'sheet.cond.add')}>
                        {unused.map((c) => (
                          <button
                            key={c.key}
                            type="button"
                            onClick={() => {
                              setCond(c.key, { include: [], exclude: [], excluding: false });
                              setAdding(false);
                            }}
                            className="rounded-md border bg-card px-2 py-1 text-xs hover:bg-accent"
                          >
                            {c.label}
                          </button>
                        ))}
                      </div>
                    ) : (
                      <Button
                        variant="outline"
                        size="sm"
                        className="w-fit"
                        onClick={() => {
                          setAdding(true);
                        }}
                      >
                        <PlusIcon /> {tx('firewall', 'sheet.cond.add')}
                      </Button>
                    ))}
                </div>
                {open !== undefined && (
                  <Alert variant="destructive">
                    <TriangleAlertIcon />
                    {/* nothing is open yet: say what saving would do, and ask for a second thought */}
                    <AlertTitle>{tx('firewall', 'sheet.open.title')}</AlertTitle>
                    <AlertDescription>
                      {tx('firewall', 'ruleSheet.ifYouSaveThisRule')} {open.from}{' '}
                      {tx('firewall', 'ruleSheet.canReachEveryPortOn')} {open.to}
                      {tx('firewall', 'ruleSheet.pleaseReconsiderAddThePortsItNeeds')}
                      <label className="mt-1 flex items-center gap-2 text-foreground">
                        <input
                          type="checkbox"
                          checked={f.openAll}
                          onChange={(e) => {
                            form.setFieldValue('openAll', e.target.checked);
                          }}
                        />
                        {tx('firewall', 'sheet.open.anyway')}
                      </label>
                    </AlertDescription>
                  </Alert>
                )}
              </div>
            </TabPanel>
            <TabPanel prefix={id} id="action" value={tab}>
              <div className="flex flex-col gap-5">
                <div className="grid gap-3">
                  <h3>
                    <FieldLabel label={tx('firewall', 'sheet.action.title')} opt="target" />
                  </h3>
                  {verdict !== undefined ? (
                    <ChoiceCards
                      label={tx('firewall', 'rules.column.action')}
                      columns={3}
                      value={f.target}
                      onChange={(v) => {
                        form.setFieldValue('target', v);
                      }}
                      options={verdicts.map(({ target, hint }) => ({
                        value: target,
                        label: (
                          <span className="flex items-center gap-3 capitalize sm:flex-col sm:items-start sm:gap-2">
                            <ActionDiagram target={target} />
                            {verdictLabel(target)}
                          </span>
                        ),
                        hint: tx('firewall', hint),
                      }))}
                    />
                  ) : (
                    <p className="text-sm text-muted-foreground">
                      {ruleVerb(f.target).verb} (<span className="font-mono">{f.target}</span>
                      {tx('firewall', 'ruleSheet.setInLuCIKeptAsItIs')}
                    </p>
                  )}
                </div>
                <div className="grid gap-1.5">
                  <FieldLabel htmlFor={`${id}-limit`} label={tx('firewall', 'sheet.limit.label')} opt="limit · limit_burst" />
                  <div className="flex flex-wrap items-center gap-2">
                    <Input
                      id={`${id}-limit`}
                      className="w-40 tabular"
                      value={f.limit}
                      placeholder={tx('firewall', 'sheet.limit.placeholder')}
                      aria-invalid={errors.limit !== undefined}
                      onChange={(e) => {
                        form.setFieldValue('limit', e.target.value);
                      }}
                    />
                    <span className="text-xs text-muted-foreground">{tx('firewall', 'sheet.limit.burst')}</span>
                    <Input
                      aria-label={tx('firewall', 'sheet.limit.burstLabel')}
                      className="w-24 tabular"
                      value={f.limitBurst}
                      placeholder="5"
                      disabled={f.limit.trim() === ''}
                      onChange={(e) => {
                        form.setFieldValue('limitBurst', e.target.value);
                      }}
                    />
                  </div>
                  <p className={cn('text-xs', errors.limit === undefined ? 'text-muted-foreground' : 'text-destructive')}>
                    {errors.limit ?? tx('firewall', 'sheet.limit.hint')}
                  </p>
                </div>
                <div className="grid gap-1.5">
                  <FieldLabel htmlFor={`${id}-log`} label={tx('firewall', 'sheet.log.label')} opt="log" />
                  <Input
                    id={`${id}-log`}
                    className="font-mono"
                    value={f.log}
                    placeholder={tx('firewall', 'sheet.log.placeholder')}
                    aria-invalid={errors.log !== undefined}
                    onChange={(e) => {
                      form.setFieldValue('log', e.target.value);
                    }}
                  />
                  <p className={cn('text-xs', errors.log === undefined ? 'text-muted-foreground' : 'text-destructive')}>
                    {errors.log ?? tx('firewall', 'sheet.log.hint')}
                  </p>
                </div>
                <SwitchRow
                  id={`${id}-enabled`}
                  checked={f.enabled}
                  onChange={(v) => {
                    form.setFieldValue('enabled', v);
                  }}
                  title={
                    <span className="flex items-center gap-2">
                      {tx('firewall', 'sheet.enabled.title')} <Opt>{ENABLED_OPTION}</Opt>
                    </span>
                  }
                  hint={tx('firewall', 'sheet.enabled.hint')}
                />
              </div>
            </TabPanel>
            <TabPanel prefix={id} id="schedule" value={tab}>
              <div className="flex flex-col gap-5">
                <div className="grid gap-3">
                  <h3 className="flex flex-wrap items-center gap-2 text-sm font-medium">
                    {tx('firewall', 'sheet.when.title')} <Opt>{SCHEDULE_OPTIONS}</Opt>
                  </h3>
                  <Segmented<'always' | 'times'>
                    label={tx('firewall', 'sheet.when.label')}
                    value={f.scheduled ? 'times' : 'always'}
                    onChange={(v) => {
                      form.setFieldValue('scheduled', v === 'times');
                    }}
                    options={[
                      { value: 'always', label: tx('firewall', 'sheet.when.always') },
                      { value: 'times', label: tx('firewall', 'sheet.when.times') },
                    ]}
                  />
                </div>
                <RuleHours schedule={schedule} invalid={errors.schedule !== undefined} />
                {f.scheduled && (
                  <ScheduleFields
                    id={`${id}-schedule`}
                    value={f.schedule}
                    onChange={(s) => {
                      form.setFieldValue('schedule', s);
                    }}
                  />
                )}
              </div>
            </TabPanel>
            {rule !== undefined && rule.extra.length > 0 && (
              <p className="text-xs text-muted-foreground">
                {tx('firewall', 'ruleSheet.alsoSetInLuCIOrByHand')} <span className="font-mono">{rule.extra.join(', ')}</span>.
              </p>
            )}
          </div>
          <div className="border-t px-4 py-5 sm:px-6">
            <UciPreview type="rule" original={last} changes={changes} />
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 border-t px-4 py-3 sm:px-6">
          <div className="flex items-center gap-3">
            {rule !== undefined && onDelete !== undefined && (
              <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onDelete}>
                <Trash2Icon /> {tx('firewall', 'delete.action')}
              </Button>
            )}
            {problem !== undefined && <p className="text-xs font-medium text-destructive">{problem}</p>}
            <p className={cn('text-xs text-muted-foreground', problem !== undefined && 'sr-only')}>
              {Object.keys(errors).length > 0
                ? tx('firewall', 'sheet.footer.invalid')
                : changes.length === 0
                  ? tx('firewall', 'sheet.footer.none')
                  : tx('firewall', 'sheet.footer.changes', { count: changes.length })}
            </p>
          </div>
          <div className="ml-auto flex gap-2">
            <Button variant="ghost" onClick={onClose}>
              {tx('firewall', 'confirm.cancel')}
            </Button>
            <Button disabled={Object.keys(errors).length > 0 || changes.length === 0 || submitting} onClick={settings.save}>
              {tx('firewall', 'sheet.save')}
            </Button>
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}
