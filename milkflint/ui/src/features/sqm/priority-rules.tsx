import { ChevronsDownUpIcon, ChevronsUpDownIcon, Gamepad2Icon, LayoutGridIcon, PlusIcon, SearchIcon, XIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { cn } from '@/lib/utils';
import type { SqmForm } from './model';
import { PresetDialog, type LibraryView } from './preset-dialog';
import { deviceFor, type PriorityDevice } from './priority-devices';
import { matchesRule, shadowedRules } from './priority-match';
import { type AppPreset, fromRule, maxRules, newRule, priorities, type PriorityRule, ruleProblem } from './priority-presets';
import { ruleColumns, RuleRow } from './priority-rule-row';

const title = (s: string): string => s.slice(0, 1).toUpperCase() + s.slice(1);
interface RulesProps {
  form: SettingsFormApi<SqmForm>;
  rules: PriorityRule[];
  devices: PriorityDevice[];
  presets: AppPreset[];
  hits: Record<string, number> | undefined;
  ignoresMarks: boolean;
  showFirst: boolean;
}

export function Rules({ form, rules, devices, presets, hits, ignoresMarks, showFirst }: RulesProps): ReactElement {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const [view, show] = useState<LibraryView>();
  const [search, setSearch] = useState('');
  const [priority, setPriority] = useState('all');
  const [expanded, expand] = useState<Set<number>>(() => new Set(showFirst ? [0] : []));
  // Keep edited rows in place when their new name, priority or address
  // stops matching. A fresh search or folding the editor releases them.
  const [editing, setEditing] = useState<Set<number>>(new Set());
  const filtering = search.trim() !== '' || priority !== 'all';
  const blocked = useMemo(() => shadowedRules(rules, ignoresMarks), [rules, ignoresMarks]);
  // Keep original indices for hit counters, precedence, validation and edits.
  const rows = useMemo(
    () =>
      rules.map((rule, i) => {
        const device = deviceFor(devices, rule.device);
        const error = ruleProblem(rule);
        const matches = (priority === 'all' || rule.priority === priority) && matchesRule(rule, i, device, search);
        return { rule, i, device, error, matches };
      }),
    [rules, devices, search, priority],
  );
  const visible = rows.filter(({ matches, i }) => matches || editing.has(i));
  const hiddenError = rows.find(({ error, matches, i }) => error !== undefined && !matches && !editing.has(i));
  const allOpen = visible.length > 0 && visible.every(({ i }) => expanded.has(i));
  const full = rules.length >= maxRules;
  const clear = (): void => {
    setSearch('');
    setPriority('all');
    setEditing(new Set());
    input.current?.focus();
  };
  const focusRule = (index: number): void => {
    requestAnimationFrame(() => {
      (document.getElementById(id + '-' + String(index) + '-toggle') ?? input.current)?.focus();
    });
  };
  const update = (next: PriorityRule[]): void => {
    form.setFieldValue('rules', next);
  };
  const add = (extra: PriorityRule[]): void => {
    if (extra.length === 0) return;
    setSearch('');
    setPriority('all');
    setEditing(new Set());
    // A batch is easier to review as rows. A single addition opens for editing.
    expand(extra.length === 1 ? new Set(expanded).add(rules.length) : new Set());
    update([...rules, ...extra]);
    const first = id + '-' + String(rules.length);
    requestAnimationFrame(() => {
      document.getElementById(first + (extra.length === 1 ? '-name' : '-toggle'))?.focus();
    });
  };
  const move = (i: number, by: -1 | 1): void => {
    const to = i + by;
    const copy = [...rules];
    const [item] = copy.splice(i, 1);
    if (filtering || item === undefined || to < 0 || to >= rules.length) return;
    copy.splice(to, 0, item);
    expand(new Set([...expanded].map((n) => (n === i ? to : n === to ? i : n))));
    update(copy);
    const up = to === rules.length - 1 || (to !== 0 && by < 0);
    requestAnimationFrame(() => {
      document.getElementById(id + '-' + String(to) + (up ? '-up' : '-down'))?.focus();
    });
  };
  const remove = (i: number): void => {
    const shift = (set: Set<number>): Set<number> => new Set([...set].filter((n) => n !== i).map((n) => (n > i ? n - 1 : n)));
    expand(shift(expanded));
    setEditing(shift(editing));
    update(rules.filter((_, j) => j !== i));
    const other = visible.find((row) => row.i > i) ?? visible.findLast((row) => row.i < i);
    requestAnimationFrame(() => {
      const target =
        other === undefined
          ? input.current
          : document.getElementById(id + '-' + String(other.i > i ? other.i - 1 : other.i) + '-toggle');
      (target ?? document.getElementById(id + '-add'))?.focus();
    });
  };
  const toggle = (indices: number[], open: boolean): void => {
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
  };
  return (
    <section aria-labelledby={id + '-title'} className="@container/rules grid min-w-0 gap-3 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 id={id + '-title'} className="font-semibold">
          Rules and exceptions
        </h4>
        <div className="flex flex-wrap gap-2">
          <Button
            size="sm"
            type="button"
            variant="outline"
            onClick={() => {
              show({ page: 'list' });
            }}
          >
            <LayoutGridIcon aria-hidden />
            Application presets
          </Button>
          <Button
            size="sm"
            type="button"
            id={id + '-add'}
            disabled={full}
            onClick={() => {
              add([newRule()]);
            }}
          >
            <PlusIcon aria-hidden />
            Add rule
          </Button>
        </div>
      </div>
      {view !== undefined && (
        <PresetDialog
          view={view}
          show={show}
          rules={rules}
          presets={presets}
          devices={devices}
          setPresets={(next) => {
            form.setFieldValue('presets', next);
          }}
          addRules={add}
        />
      )}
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
              aria-label="Search rules"
              placeholder="Search by rule, device or port"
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
                aria-label="Clear search"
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
            <SelectTrigger aria-label="Filter rules by priority" className="w-auto min-w-36">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">All priorities</SelectItem>
              {priorities.map((p) => (
                <SelectItem value={p} key={p}>
                  {title(p)}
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
              {allOpen ? 'Collapse all' : 'Expand all'}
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
            {rows.filter((r) => r.matches).length} of {rules.length} rules match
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
              Check rule {hiddenError.i + 1}
            </Button>
          )}
          <Button type="button" variant="link" className="text-xs" onClick={clear}>
            Clear filters
          </Button>
        </div>
      )}
      {rules.length === 0 || visible.length === 0 ? (
        <div className="grid justify-items-center gap-1 rounded-lg border border-dashed bg-muted/30 px-4 py-6 text-center">
          <p className="font-medium">{rules.length === 0 ? 'No custom rules yet' : 'No matching rules'}</p>
          <p className="text-xs text-muted-foreground">
            {rules.length === 0
              ? 'Add a rule or choose an application preset to get started.'
              : 'Try a device name, an address or a port number.'}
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
              <span>Rule</span>
              <span>Source</span>
              <span>Traffic</span>
              <span>Priority</span>
              <span className="text-right">LAN hits</span>
            </div>
            <span className="w-12 text-center">Enabled</span>
          </div>
          <ol aria-label="Priority rules" className="min-w-0 divide-y">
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
                  count={hits?.['rule_' + String(i)]}
                  blockers={blockers}
                  presetBlocked={rule.preset === true && blockers?.some((n) => rules[n]?.preset !== true) === true}
                  change={(patch) => {
                    if (filtering) setEditing((prev) => new Set(prev).add(i));
                    update(rules.map((item, j) => (i === j ? { ...item, ...patch } : item)));
                  }}
                  toggle={(on) => {
                    toggle([i], on);
                  }}
                  reveal={() => {
                    clear();
                    focusRule(i);
                  }}
                  collapse={() => {
                    toggle([i], false);
                    focusRule(i);
                  }}
                  savePreset={() => {
                    show({ page: 'edit', draft: fromRule(rule) });
                  }}
                  move={(by) => {
                    move(i, by);
                  }}
                  remove={() => {
                    remove(i);
                  }}
                />
              );
            })}
          </ol>
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 text-xs text-muted-foreground">
        <span>
          {rules.length} of {maxRules} rules · First matching override wins. Main LAN presets run last.
        </span>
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
          Add Bedrock preset
        </Button>
      </div>
    </section>
  );
}
