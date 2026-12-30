import { priorityLabel } from './priority-labels';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import {
  BookmarkIcon,
  ChevronRightIcon,
  CloudIcon,
  Gamepad2Icon,
  HeadsetIcon,
  InfoIcon,
  LayoutGridIcon,
  type LucideIcon,
  MonitorPlayIcon,
  SearchIcon,
  JoystickIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode, useId, useMemo, useRef } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { cn } from '@/lib/utils';
import {
  categoryLabel,
  descriptionFor,
  entriesFor,
  type Entry,
  type Filter,
  groups,
  initialMenu,
  type MenuState,
  searchEntries,
} from './preset-catalogue';
import { type AppPreset, portSummary } from './priority-presets';

const icons: Record<Filter, LucideIcon> = {
  All: LayoutGridIcon,
  Consoles: Gamepad2Icon,
  Games: JoystickIcon,
  Streaming: MonitorPlayIcon,
  'Calls & chat': HeadsetIcon,
  Transfers: CloudIcon,
  'My presets': BookmarkIcon,
};

export function Accuracy({ item }: { item?: AppPreset }): ReactElement {
  const detail = item && descriptionFor(item)?.hint;
  return (
    <div className="flex items-start gap-2 rounded-lg bg-muted px-3 py-2.5 text-xs leading-relaxed">
      <InfoIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
      <div>
        <p>
          <strong className="font-semibold">{tx('priorities', 'presetMenu.presetsCanBeInaccurate')}</strong>{' '}
          {tx('priorities', 'presetMenu.appsCanSharePortsOrChangeThem')}
        </p>
        {detail !== undefined && <p className="mt-1">{detail}</p>}
      </div>
    </div>
  );
}

function serviceText(item: AppPreset): string {
  const first = item.services[0];
  if (!first) return tx('priorities', 'presetMenu.noServices');
  const transport = first.protocol === 'any' ? tx('priorities', 'presetMenu.tCPUDP') : first.protocol.toUpperCase();
  const direction =
    first.sourcePorts !== undefined && first.sourcePorts !== '' && first.ports === ''
      ? tx('priorities', 'presetMenu.clientPort', { port: first.sourcePorts })
      : portSummary(first);
  const summary = transport + ' ' + direction;
  if (item.services.length === 1) return summary;
  if (
    item.services.length === 2 &&
    item.services.every(
      (s) => s.protocol === first.protocol && (s.sourcePorts ?? '') === '' && (s.ports6 ?? '') === '' && s.ports !== '',
    )
  )
    return summary + ', ' + (item.services[1]?.ports ?? '');
  return tx('priorities', 'presetMenu.plusMore', { summary, count: item.services.length - 1 });
}

function MatchLine({ entry }: { entry: Entry }): ReactElement {
  const item = entry.item;
  if (!item)
    return (
      <p className="text-xs text-muted-foreground">
        {entry.group === 'Consoles'
          ? tx('priorities', 'presetMenu.switchSwitch2MatchByConnection')
          : tx('priorities', 'presetMenu.matchByConnection')}
      </p>
    );
  return (
    <div className="flex flex-wrap items-baseline gap-x-1.5 text-xs">
      {entry.group === 'Consoles' && (
        <span className="text-muted-foreground">
          {entry.name === 'Xbox Live' ? tx('priorities', 'presetMenu.oneSeriesXS') : tx('priorities', 'presetMenu.pS5PS4')} ·
        </span>
      )}
      <span className="font-medium capitalize">
        {[...new Set(item.services.map((s) => priorityLabel(s.priority)))].join(' / ')}
      </span>
      <span aria-hidden className="text-muted-foreground">
        ·
      </span>
      <span className="text-muted-foreground tabular">{serviceText(item)}</span>
    </div>
  );
}

interface MenuProps {
  presets: AppPreset[];
  state: MenuState;
  change: (next: MenuState) => void;
  choose: (item: AppPreset) => void;
  guide: (entry: Entry) => void;
  manage?: (item: AppPreset, personal: boolean) => ReactNode;
}

// Both entry points share search, categories, warnings and built-ins. A
// guide deliberately has no Apply button, including in the device picker.
export function PresetMenu({ presets, state, change, choose, guide, manage }: MenuProps): ReactElement {
  const id = useId();
  const list = useRef<HTMLDivElement>(null);
  const { category, query } = state;
  const items = useMemo(() => entriesFor(presets), [presets]);
  const results = useMemo(() => searchEntries(items, query), [items, query]);
  const visible = useMemo(
    () => (category === 'All' ? results : results.filter((e) => e.group === category)),
    [results, category],
  );
  const filters: Filter[] = ['All', ...groups];
  const counts = useMemo(() => {
    const map = new Map<Filter, number>([['All', results.length]]);
    for (const entry of results) map.set(entry.group, (map.get(entry.group) ?? 0) + 1);
    return map;
  }, [results]);
  const count = (f: Filter) => counts.get(f) ?? 0;
  const update = (next: MenuState) => {
    if (list.current) list.current.scrollTop = 0;
    change(next);
  };
  const groupNames: Filter[] = category === 'All' ? ['My presets', ...groups.filter((g) => g !== 'My presets')] : [category];
  return (
    <div className="@container/library flex min-h-64 min-w-0 flex-1 flex-col gap-3">
      <div className="grid gap-2 @min-[26rem]/library:grid-cols-[minmax(0,1fr)_auto] @min-[40rem]/library:grid-cols-1">
        <div className="relative">
          <SearchIcon aria-hidden className="pointer-events-none absolute top-3 left-3 size-4 text-muted-foreground" />
          <Input
            aria-label={
              manage ? tx('priorities', 'presetMenu.searchPresets') : tx('priorities', 'presetMenu.searchApplicationPresets')
            }
            type="search"
            placeholder={tx('priorities', 'presetMenu.searchGamesAppsOrPorts')}
            className="h-10 pl-9"
            value={query}
            onChange={(e) => {
              update({ ...state, query: e.target.value });
            }}
          />
        </div>
        <div className="@min-[40rem]/library:hidden">
          <Select
            value={category}
            onValueChange={(value) => {
              const choice = filters.find((f) => f === value);
              if (choice !== undefined) update({ ...state, category: choice });
            }}
          >
            <SelectTrigger aria-label={tx('priorities', 'presetMenu.presetCategory')} className="h-10">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {filters.map((f) => (
                <SelectItem value={f} key={f}>
                  {f === 'All' ? tx('priorities', 'presetMenu.allCategories') : categoryLabel(f)} · {count(f)}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>
      <div className="grid min-h-0 flex-1 grid-cols-1 @min-[40rem]/library:grid-cols-[11rem_minmax(0,1fr)]">
        <div
          role="group"
          aria-label={tx('priorities', 'presetMenu.presetCategories')}
          className="hidden min-h-0 flex-col gap-1 overflow-y-auto border-r pr-3 @min-[40rem]/library:flex"
        >
          {filters.map((f) => {
            const Icon = icons[f];
            return (
              <button
                type="button"
                key={f}
                aria-pressed={category === f}
                onClick={() => {
                  update({ ...state, category: f });
                }}
                className={cn(
                  'flex min-h-10 cursor-pointer items-center gap-2 rounded-lg px-2.5 text-left text-sm',
                  category === f ? 'bg-primary-subtle font-semibold text-primary-subtle-foreground' : 'hover:bg-accent',
                )}
              >
                <Icon aria-hidden className="size-4" />
                {categoryLabel(f)}
                <span className="ml-auto text-xs tabular">{count(f)}</span>
              </button>
            );
          })}
        </div>
        <div ref={list} className="min-h-0 overflow-y-auto overscroll-contain pr-1 @min-[40rem]/library:pl-4">
          <p className="sr-only" role="status">
            <T ns="priorities" k="presetMenu.resultsIn" values={{ length: visible.length, category: categoryLabel(category) }} />
          </p>
          {visible.length === 0 && (
            <div className="grid justify-items-start gap-2 py-5">
              <p className="font-medium">
                {category === 'My presets' && presets.length === 0
                  ? tx('priorities', 'presetMenu.noPersonalPresetsYet')
                  : tx('priorities', 'presetMenu.noMatchingPresets')}
              </p>
              <p className="text-xs text-muted-foreground">{tx('priorities', 'presetMenu.tryAnotherNameOrSearchByA')}</p>
              <Button
                type="button"
                variant="outline"
                onClick={() => {
                  update(initialMenu);
                }}
              >
                {tx('priorities', 'presetMenu.showAllPresets')}
              </Button>
            </div>
          )}
          {groupNames.map((name) => {
            const entries = visible.filter((e) => e.group === name);
            if (entries.length === 0) return null;
            return (
              <section key={name} className="mb-4 grid min-w-0 grid-cols-1">
                <h3 className="flex items-center gap-2 border-b py-2 text-xs font-semibold text-muted-foreground">
                  {categoryLabel(name)}
                  <span className="font-normal tabular">{entries.length}</span>
                </h3>
                <div className="divide-y">
                  {entries.map((entry) => {
                    const { item } = entry;
                    const index = items.indexOf(entry);
                    const title = id + '-name-' + String(index);
                    const personal = entry.group === 'My presets';
                    return (
                      <div
                        key={entry.name}
                        role="group"
                        aria-labelledby={title}
                        className="relative flex min-w-0 flex-wrap items-center justify-between gap-x-3 gap-y-2 py-3"
                      >
                        <div className="grid min-w-0 flex-1 basis-44 gap-1 wrap-anywhere">
                          <span id={title} className="font-medium">
                            {entry.name}
                          </span>
                          <MatchLine entry={entry} />
                        </div>
                        <div className="flex flex-wrap items-center gap-1">
                          <Button
                            type="button"
                            variant={item ? 'outline' : 'link'}
                            size="sm"
                            className="min-h-9 px-2.5"
                            id={'preset-' + String(index)}
                            aria-describedby={title}
                            aria-label={
                              manage
                                ? undefined
                                : tx('priorities', item ? 'presetMenu.reviewNamed' : 'presetMenu.findNamed', { name: entry.name })
                            }
                            onClick={() => {
                              if (item) choose(item);
                              else guide(entry);
                            }}
                          >
                            {item
                              ? manage
                                ? tx('priorities', 'presetMenu.apply')
                                : tx('priorities', 'presetMenu.review')
                              : tx('priorities', 'presetMenu.findTraffic')}
                            <ChevronRightIcon aria-hidden />
                          </Button>
                          {item && manage?.(item, personal)}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            );
          })}
        </div>
      </div>
    </div>
  );
}
