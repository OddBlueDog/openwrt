import { priorityLabel } from './priority-labels';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { ArrowDownIcon, ChevronsDownUpIcon, ChevronsUpDownIcon, Gamepad2Icon, SearchIcon, XIcon } from 'lucide-react';
import { memo, type ReactElement, useCallback, useMemo } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { cn } from '@/lib/utils';
import type { PriorityForm } from './model';
import { focusAfterRender } from '@/lib/focus';
import type { useRuleWorkspace } from './use-rule-workspace';
import { deviceAt, deviceKey, ownersOf, type PriorityDevice } from './priority-devices';
import type { PriorityContext } from './priority-context';
import { matchesRule, shadowedRules } from './priority-match';
import { silentReason } from './priority-reasons';
import { fromRule, maxRules, newRule, priorities, type PriorityRule, ruleProblem } from './priority-presets';
import { ruleActivity } from './priority-history';
import type { LanRead } from './priority-readings';
import { ruleColumns, RuleRow, type RuleRowActions } from './priority-rule-row';

interface RulesProps {
  form: SettingsFormApi<PriorityForm>;
  rules: PriorityRule[];
  devices: PriorityDevice[];
  /** the device list has been read: a device missing from it isn't seen by the router */
  known: boolean;
  context: PriorityContext;
  lan: LanRead;
  check: (index: number, trigger: HTMLButtonElement, covered: boolean) => void;
  inspect: (key: string) => void;
  ignoresMarks: boolean;
  list: ReturnType<typeof useRuleWorkspace>['list'];
  add: (rules: PriorityRule[]) => void;
}

export const Rules = memo(function Rules({
  form,
  rules,
  devices,
  known,
  context,
  lan,
  check,
  inspect,
  ignoresMarks,
  list,
  add,
}: RulesProps): ReactElement {
  const { id, input, show, search, setSearch, priority, setPriority, expanded, expand, editing, setEditing } = list;
  // Keep edited rows visible until the user folds them or searches again.
  const filtering = search.trim() !== '' || priority !== 'all';
  const blocked = useMemo(() => shadowedRules(rules, ignoresMarks, ownersOf(devices)), [rules, ignoresMarks, devices]);
  // Index known devices once so scanning 64 rules is O(rules + devices).
  const deviceByKey = useMemo(() => {
    const map = new Map<string, PriorityDevice>();
    for (const d of devices) {
      map.set(d.mac, d);
      for (const ip of d.ips) if (!map.has(ip)) map.set(ip, deviceAt(d, ip));
    }
    return map;
  }, [devices]);
  // Keep original indices for hit counters, precedence, validation and edits.
  const rows = useMemo(
    () =>
      rules.map((rule, i) => {
        const device = deviceByKey.get(deviceKey(rule.device));
        const error = ruleProblem(rule);
        const matches = (priority === 'all' || rule.priority === priority) && matchesRule(rule, i, device, search);
        const reason = rule.enabled && error === undefined ? silentReason(rule, device, known, context) : undefined;
        return { rule, i, device, error, matches, reason };
      }),
    [rules, deviceByKey, search, priority, known, context],
  );
  const activity = useMemo(
    () => rules.map((_, i) => (lan.history === undefined ? undefined : ruleActivity(lan.history, i))),
    [rules, lan.history],
  );
  const visible = useMemo(() => rows.filter(({ matches, i }) => matches || editing.has(i)), [rows, editing]);
  const hiddenError = rows.find(({ error, matches, i }) => error !== undefined && !matches && !editing.has(i));
  const allOpen = visible.length > 0 && visible.every(({ i }) => expanded.has(i));
  const full = rules.length >= maxRules;
  const clear = useCallback((): void => {
    setSearch('');
    setPriority('all');
    setEditing(new Set());
    input.current?.focus();
  }, [input, setEditing, setPriority, setSearch]);
  const focusRule = useCallback(
    (index: number): void => {
      requestAnimationFrame(() => {
        (document.getElementById(id + '-' + String(index) + '-toggle') ?? input.current)?.focus();
      });
    },
    [id, input],
  );
  const toggle = useCallback(
    (indices: number[], open: boolean): void => {
      const next = new Set(expanded);
      const pinned = new Set(editing);
      for (const i of indices) {
        if (open) next.add(i);
        else {
          next.delete(i);
          pinned.delete(i);
        }
      }
      expand(next);
      setEditing(pinned);
    },
    [editing, expand, expanded, setEditing],
  );
  // Keep row action references independent of live counter ticks so idle
  // rows and expanded editors do not re-render every two seconds.
  const actions = useMemo<RuleRowActions>(
    () => ({
      check,
      inspect: (i) => {
        inspect('rule_' + String(i));
      },
      showBlocker: (index) => {
        clear();
        expand(new Set(expanded).add(index));
        focusRule(index);
      },
      change: (i, patch) => {
        if (filtering) setEditing((prev) => new Set(prev).add(i));
        form.setFieldValue(
          'rules',
          rules.map((item, j) => (i === j ? { ...item, ...patch } : item)),
        );
      },
      toggle: (i, open) => {
        toggle([i], open);
      },
      reveal: (i) => {
        clear();
        focusRule(i);
      },
      collapse: (i) => {
        toggle([i], false);
        focusRule(i);
      },
      savePreset: (rule) => {
        show({ page: 'edit', draft: fromRule(rule) });
      },
      move: (i, by) => {
        const to = i + by;
        const copy = [...rules];
        const [item] = copy.splice(i, 1);
        if (filtering || item === undefined || to < 0 || to >= rules.length) return;
        copy.splice(to, 0, item);
        expand(new Set([...expanded].map((n) => (n === i ? to : n === to ? i : n))));
        form.setFieldValue('rules', copy);
        const up = to === rules.length - 1 || (to !== 0 && by < 0);
        requestAnimationFrame(() => {
          document.getElementById(id + '-' + String(to) + (up ? '-up' : '-down'))?.focus();
        });
      },
      remove: (i) => {
        const shift = (set: Set<number>): Set<number> => new Set([...set].filter((n) => n !== i).map((n) => (n > i ? n - 1 : n)));
        expand(shift(expanded));
        setEditing(shift(editing));
        form.setFieldValue(
          'rules',
          rules.filter((_, j) => j !== i),
        );
        const other = visible.find((row) => row.i > i) ?? visible.findLast((row) => row.i < i);
        requestAnimationFrame(() => {
          const target =
            other === undefined
              ? input.current
              : document.getElementById(id + '-' + String(other.i > i ? other.i - 1 : other.i) + '-toggle');
          (target ?? document.getElementById('priority-find'))?.focus();
        });
      },
    }),
    [
      check,
      clear,
      editing,
      expand,
      expanded,
      filtering,
      focusRule,
      form,
      id,
      input,
      inspect,
      rules,
      setEditing,
      show,
      toggle,
      visible,
    ],
  );
  return (
    <section aria-labelledby={id + '-title'} className="@container/rules grid min-w-0 gap-3 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-baseline gap-x-3">
          <h2 tabIndex={-1} id={id + '-title'} className="text-base font-semibold">
            {tx('priorities', 'priorityRules.rulesAndExceptions')}
          </h2>
          <span className="text-xs text-muted-foreground tabular">
            <T ns="priorities" k="priorityRules.ofRules" values={{ length: rules.length, maxRules }} />
          </span>
        </div>
        {rules.length > 0 && (
          <Button
            type="button"
            variant="link"
            className="h-auto min-h-8 gap-1 px-0 text-xs"
            onClick={() => {
              focusAfterRender(() => document.querySelector('#priority-details [role="tab"][aria-selected="true"]'));
            }}
          >
            {tx('priorities', 'priorityOverview.priorityDetails')} <ArrowDownIcon aria-hidden />
          </Button>
        )}
      </div>
      {rules.length > 0 && (
        <div className="flex flex-wrap items-center gap-2">
          <div className="relative w-full min-w-0 @min-[34rem]/rules:flex-1">
            <SearchIcon
              aria-hidden
              className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
            />
            <Input
              type="search"
              ref={input}
              aria-label={tx('priorities', 'priorityRules.searchRules')}
              placeholder={tx('priorities', 'priorityRules.searchByRuleDeviceOrPort')}
              className="px-9 [&::-webkit-search-cancel-button]:hidden"
              value={search}
              onChange={(e) => {
                setSearch(e.target.value);
                setEditing(new Set());
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  const first = visible[0];
                  if (visible.length === 1 && first !== undefined) {
                    toggle([first.i], true);
                    focusRule(first.i);
                  }
                }
                if (e.key === 'Escape' && search !== '') {
                  e.preventDefault();
                  setSearch('');
                  setEditing(new Set());
                }
              }}
            />
            {search !== '' && (
              <Button
                type="button"
                aria-label={tx('priorities', 'priorityRules.clearSearch')}
                variant="ghost"
                size="icon"
                className="absolute top-0 right-0 text-muted-foreground"
                onClick={() => {
                  setSearch('');
                  setEditing(new Set());
                  input.current?.focus();
                }}
              >
                <XIcon aria-hidden />
              </Button>
            )}
          </div>
          <Select
            value={priority}
            onValueChange={(v) => {
              setPriority(v);
              setEditing(new Set());
            }}
          >
            <SelectTrigger aria-label={tx('priorities', 'priorityRules.filterRulesByPriority')} className="w-auto min-w-36">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">{tx('priorities', 'priorityRules.allPriorities')}</SelectItem>
              {priorities.map((p) => (
                <SelectItem value={p} key={p}>
                  {priorityLabel(p)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {rules.length > 1 && (
            <Button
              variant="ghost"
              size="sm"
              type="button"
              className="ml-auto px-2"
              disabled={visible.length === 0}
              onClick={() => {
                toggle(
                  visible.map((row) => row.i),
                  !allOpen,
                );
              }}
            >
              {allOpen ? <ChevronsDownUpIcon aria-hidden /> : <ChevronsUpDownIcon aria-hidden />}
              {allOpen ? tx('priorities', 'priorityRules.collapseAll') : tx('priorities', 'priorityRules.expandAll')}
            </Button>
          )}
        </div>
      )}
      <datalist id={id}>
        {devices.map((n) => (
          <option key={n.mac} value={n.mac}>
            {[n.name, n.ips[0]].filter(Boolean).join(' · ')}
          </option>
        ))}
      </datalist>
      {filtering && (
        <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
          <span role="status">
            <T
              ns="priorities"
              k="priorityRules.ofRulesMatch"
              values={{ value: rows.filter((r) => r.matches).length, length: rules.length }}
            />
          </span>
          {hiddenError !== undefined && (
            <Button
              type="button"
              variant="link"
              className="text-xs text-destructive"
              onClick={() => {
                clear();
                expand(new Set(expanded).add(hiddenError.i));
                focusRule(hiddenError.i);
              }}
            >
              {tx('priorities', 'priorityRules.fixRule')}
              {hiddenError.i + 1}
            </Button>
          )}
          <Button type="button" variant="link" className="text-xs" onClick={clear}>
            {tx('priorities', 'priorityRules.clearFilters')}
          </Button>
        </div>
      )}
      {rules.length === 0 || visible.length === 0 ? (
        <div className="flex flex-wrap items-baseline gap-x-2 border-y py-4">
          <p className="font-medium">
            {rules.length === 0
              ? tx('priorities', 'priorityRules.noCustomRulesYet')
              : tx('priorities', 'priorityRules.noMatchingRules')}
          </p>
          <p className="text-xs text-muted-foreground">
            {rules.length === 0
              ? tx('priorities', 'priorityRules.startWithFindTrafficAPresetOr')
              : tx('priorities', 'priorityRules.tryADeviceNameAnAddressOr')}
          </p>
        </div>
      ) : (
        <div className="min-w-0 rounded-lg border">
          <div
            aria-hidden
            className="hidden items-center gap-3 rounded-t-lg border-b bg-muted/70 px-3 py-2 text-xs font-medium text-muted-foreground @min-[45rem]/rules:flex"
          >
            <div className={cn('grid min-w-0 flex-1 items-center', ruleColumns)}>
              <span />
              <span className="text-center">#</span>
              <span>{tx('priorities', 'priorityActivity.rule')}</span>
              <span>{tx('priorities', 'priorityCheck.source')}</span>
              <span>{tx('priorities', 'priorityRules.traffic')}</span>
              <span>{tx('priorities', 'priorityOrder.priority2')}</span>
              <span className="text-right">{tx('priorities', 'priorityRules.outgoingMatches')}</span>
            </div>
            <span className="w-12 text-center">{tx('priorities', 'priorityMatch.enabled')}</span>
          </div>
          <ol aria-label={tx('priorities', 'page.priorityRules')} className="min-w-0 divide-y">
            {visible.map((row) => {
              const { rule, i } = row;
              const blockers = blocked.get(i);
              const open = expanded.has(i);
              return (
                <RuleRow
                  key={i}
                  list={id}
                  row={row}
                  open={open}
                  last={i === rules.length - 1}
                  filtering={filtering}
                  activity={activity[i]}
                  state={lan.state}
                  blockers={blockers}
                  presetBlocked={rule.preset === true && blockers?.some((n) => rules[n]?.preset !== true) === true}
                  actions={actions}
                />
              );
            })}
          </ol>
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-xs text-muted-foreground">
        <span>{tx('priorities', 'priorityRules.firstMatchingOverrideWinsMainLANPresets')}</span>
        <Button
          type="button"
          size="sm"
          variant="ghost"
          className="px-1 text-xs"
          disabled={full}
          onClick={() => {
            add([{ ...newRule('', true), name: 'Minecraft Bedrock' }]);
          }}
        >
          <Gamepad2Icon aria-hidden />
          {tx('priorities', 'priorityRules.addBedrockPreset')}
        </Button>
      </div>
    </section>
  );
});
