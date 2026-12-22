import {
  ArrowDownIcon,
  ArrowUpIcon,
  BookmarkPlusIcon,
  ChevronRightIcon,
  ChevronUpIcon,
  Trash2Icon,
  TriangleAlertIcon,
} from 'lucide-react';
import { Link } from '@tanstack/react-router';
import { memo, type ReactElement, useCallback } from 'react';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { formatBytes, formatNumber } from '@/lib/format';
import { pageLink } from '@/lib/router';
import type { RuleActivity } from './priority-history';
import type { ReadState } from '../sqm/priority-readings';
import { cn } from '@/lib/utils';
import { anyDevice, deviceKey, isSubnet, type PriorityDevice } from './priority-devices';
import { markingLabel, priorityMap, ruleSummary } from './priority-match';
import { portSummary, type PriorityRule } from './priority-presets';
import type { SilentReason } from './priority-reasons';
import { MarkFields, SourceChoice, TrafficFields } from './priority-service';

const title = (s: string): string => s.slice(0, 1).toUpperCase() + s.slice(1);
export const ruleColumns =
  '@min-[45rem]/rules:grid-cols-[1rem_1.5rem_minmax(0,1.25fr)_minmax(0,1.2fr)_minmax(0,1.15fr)_7.25rem_7.5rem] @min-[45rem]/rules:gap-x-3';

interface RuleFieldsProps {
  id: string;
  list: string;
  rule: PriorityRule;
  device: PriorityDevice | undefined;
  change: (patch: Partial<PriorityRule>) => void;
}

const RuleFields = memo(function RuleFields({ id, list, rule, device, change }: RuleFieldsProps): ReactElement {
  return (
    <div className="grid min-w-0 gap-4 @min-[45rem]/rules:grid-cols-[minmax(0,1.65fr)_minmax(0,1fr)] @min-[45rem]/rules:gap-6">
      <div className="grid min-w-0 content-start gap-3 sm:grid-cols-2">
        <label className="grid min-w-0 gap-1" htmlFor={id + '-name'}>
          Rule name
          <Input
            id={id + '-name'}
            placeholder="Optional"
            maxLength={64}
            value={rule.name ?? ''}
            onChange={(e) => {
              change({ name: e.target.value });
            }}
          />
        </label>
        <SourceChoice
          any={rule.device === anyDevice}
          change={(any) => {
            change({ device: any ? anyDevice : '' });
          }}
        />
        {rule.device === anyDevice ? (
          <p className="text-xs text-muted-foreground sm:col-span-2">
            {rule.preset === true
              ? 'Matches unmarked traffic from any device on the main LAN.'
              : 'Matches all eligible LAN devices, including guests. Place specific exceptions first.'}
          </p>
        ) : (
          <label htmlFor={id + '-device'} className="grid min-w-0 gap-1 sm:col-span-2">
            <span className="wrap-anywhere">
              Source IP, MAC or subnet
              {device?.name !== undefined && <span className="text-muted-foreground"> · {device.name}</span>}
            </span>
            <Input
              id={id + '-device'}
              list={list}
              placeholder="IP or MAC address"
              value={rule.device}
              onChange={(e) => {
                change({ device: e.target.value.trim() });
              }}
              onBlur={() => {
                if (isSubnet(rule.device)) change({ device: deviceKey(rule.device) });
              }}
            />
          </label>
        )}
        <TrafficFields idPrefix={id} service={rule} change={change} />
        <p className="text-xs text-muted-foreground sm:col-span-2">
          Source is the LAN client. Destination is the remote service. Leave a port blank to match any port.
        </p>
      </div>
      <div className="min-w-0 border-t pt-4 @min-[45rem]/rules:border-t-0 @min-[45rem]/rules:border-l @min-[45rem]/rules:pt-0 @min-[45rem]/rules:pl-6">
        <div className="grid min-w-0 gap-3 sm:grid-cols-2 @min-[45rem]/rules:sm:[&>*]:col-span-2">
          <MarkFields service={rule} change={change} />
        </div>
      </div>
    </div>
  );
});

export interface RuleRowActions {
  check: (index: number, trigger: HTMLButtonElement, covered: boolean) => void;
  inspect: (index: number) => void;
  showBlocker: (index: number) => void;
  change: (index: number, patch: Partial<PriorityRule>) => void;
  toggle: (index: number, open: boolean) => void;
  reveal: (index: number) => void;
  collapse: (index: number) => void;
  savePreset: (rule: PriorityRule) => void;
  move: (index: number, direction: -1 | 1) => void;
  remove: (index: number) => void;
}

interface RuleRowProps {
  list: string;
  row: {
    rule: PriorityRule;
    i: number;
    device: PriorityDevice | undefined;
    error: string | undefined;
    matches: boolean;
    /** why it can't match, or isn't likely to, as far as the saved settings tell */
    reason?: SilentReason | undefined;
  };
  open: boolean;
  last: boolean;
  filtering: boolean;
  activity: RuleActivity | undefined;
  state: ReadState;
  blockers: number[] | undefined;
  presetBlocked: boolean;
  actions: RuleRowActions;
}

function sameActivity(a: RuleActivity | undefined, b: RuleActivity | undefined): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  return (
    a.hits === b.hits &&
    a.bytes === b.bytes &&
    a.rate === b.rate &&
    (a.age === undefined ? undefined : Math.round(a.age)) === (b.age === undefined ? undefined : Math.round(b.age))
  );
}

function sameRow(a: RuleRowProps, b: RuleRowProps): boolean {
  return (
    a.list === b.list &&
    a.row === b.row &&
    a.open === b.open &&
    a.last === b.last &&
    a.filtering === b.filtering &&
    a.state === b.state &&
    a.blockers === b.blockers &&
    a.presetBlocked === b.presetBlocked &&
    a.actions === b.actions &&
    sameActivity(a.activity, b.activity)
  );
}

function matchText(state: ReadState, a: RuleActivity | undefined): string {
  if (state !== 'Ready') return state;
  if (!a) return 'Unavailable';
  if (a.rate !== undefined && a.rate > 0) return 'Active · ' + formatNumber(a.rate, 1) + ' packets/s';
  if (a.age !== undefined) return 'Seen ' + String(Math.round(a.age)) + ' s ago';
  if (a.hits > 0) return 'Previously matched';
  return a.rate === undefined ? 'Waiting for readings' : 'No matches seen';
}

export const RuleRow = memo(function RuleRow({
  list: id,
  row: { rule: r, i, device, error, matches, reason },
  open,
  last,
  filtering,
  activity,
  state,
  blockers,
  presetBlocked,
  actions,
}: RuleRowProps): ReactElement {
  const change = useCallback(
    (patch: Partial<PriorityRule>) => {
      actions.change(i, patch);
    },
    [actions, i],
  );
  // nothing has matched since the rules loaded, and the saved settings say why
  const silent = reason !== undefined && blockers === undefined && (activity?.hits ?? 0) === 0 ? reason : undefined;
  const matched = matchText(state, activity);
  const text = !r.enabled
    ? 'Disabled'
    : blockers !== undefined
      ? 'Covered by rule ' + blockers.map((n) => '#' + String(n + 1)).join(', ')
      : // a device that is off is ordinary: said where the matches are, without a note under each of its rules
        silent?.kind === 'absent' && matched === 'No matches seen'
        ? 'Device not seen now'
        : matched;
  const rowId = id + '-' + String(i);
  const name = r.name?.trim() ?? '';
  const label = title(r.priority) + ' · ' + priorityMap[r.priority].code;
  const mark =
    r.preset === true ? 'Main LAN · unmarked' : r.matchDscp === undefined ? 'Override' : 'Match ' + markingLabel(r.matchDscp);
  return (
    <li className="min-w-0">
      <fieldset className="min-w-0">
        <legend className="sr-only">
          Rule {i + 1}
          {name !== '' ? ' · ' + name : ''}
        </legend>
        <div
          className={cn(
            'relative flex min-w-0 items-center gap-3 px-3 transition-colors duration-fast',
            open ? 'bg-primary-subtle' : 'hover:bg-muted/50',
          )}
        >
          <button
            type="button"
            aria-expanded={open}
            aria-controls={open ? rowId + '-editor' : undefined}
            id={rowId + '-toggle'}
            onClick={() => {
              actions.toggle(i, !open);
            }}
            aria-label={[
              'Rule ' + String(i + 1),
              name === '' ? 'Untitled rule' : name,
              ruleSummary(r, device === undefined ? [] : [device]),
              label,
              r.enabled ? 'Enabled' : 'Disabled',
              text,
            ]
              .filter(Boolean)
              .join(' · ')}
            className={cn(
              'grid min-w-0 flex-1 cursor-pointer grid-cols-[1rem_minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1 rounded-sm py-3 text-left wrap-anywhere',
              ruleColumns,
              !r.enabled && 'text-muted-foreground',
            )}
          >
            <ChevronRightIcon
              aria-hidden
              className={cn(
                'size-4 text-muted-foreground transition-transform duration-base ease-standard',
                open && 'rotate-90 text-primary',
              )}
            />
            <span className="hidden text-center text-xs text-muted-foreground tabular @min-[45rem]/rules:inline">{i + 1}</span>
            <span className="col-span-2 min-w-0 pr-14 @min-[45rem]/rules:col-span-1 @min-[45rem]/rules:pr-0">
              <span className={cn('block font-medium', open && 'text-primary-subtle-foreground')}>
                <span className="mr-2 text-xs text-muted-foreground @min-[45rem]/rules:hidden">#{i + 1}</span>
                {name === '' ? 'Untitled rule' : name}
              </span>
              <span className="block text-xs text-muted-foreground">{mark}</span>
            </span>
            <span className="col-span-2 col-start-2 min-w-0 text-xs @min-[45rem]/rules:col-auto">
              {device?.name !== undefined && <span className="block text-sm font-medium">{device.name}</span>}
              <span
                className={cn(
                  'block',
                  device?.name !== undefined && 'text-muted-foreground',
                  r.device !== anyDevice && r.device !== '' && 'font-mono',
                )}
              >
                {r.device === anyDevice ? 'Any device' : r.device === '' ? 'Choose a source' : r.device}
              </span>
            </span>
            <span className="col-span-2 col-start-2 min-w-0 text-xs @min-[45rem]/rules:col-auto">
              <span className="font-medium">{r.protocol === 'any' ? 'Any protocol' : r.protocol.toUpperCase()}</span>{' '}
              <span className="tabular">{portSummary(r)}</span>
              {r.subnet !== '' && <span className="block font-mono text-muted-foreground">{r.subnet}</span>}
            </span>
            <span className="col-start-2 mt-1 @min-[45rem]/rules:col-auto @min-[45rem]/rules:mt-0">
              <Badge variant={r.enabled && r.priority !== 'normal' ? 'default' : 'secondary'} className="px-2">
                {label}
              </Badge>
            </span>
            <span className="col-span-2 col-start-2 text-xs tabular @min-[45rem]/rules:col-auto @min-[45rem]/rules:text-right">
              <span className="text-muted-foreground @min-[45rem]/rules:hidden">Outgoing matches · </span>
              <span className={(activity?.rate ?? 0) > 0 ? 'font-medium text-primary' : undefined}>{text}</span>
            </span>
          </button>
          <div className="absolute top-3 right-3 flex w-12 justify-center @min-[45rem]/rules:static">
            <Switch
              aria-label={'Enable rule ' + String(i + 1)}
              checked={r.enabled}
              onCheckedChange={(enabled) => {
                change({ enabled });
              }}
            />
          </div>
        </div>
        {error !== undefined && <p className="px-3 py-2 text-xs text-destructive">{error}</p>}
        {blockers !== undefined && (
          <Note tone="warning" icon={<TriangleAlertIcon />} title="This rule can’t match">
            {blockers.length === 1 ? 'Rule ' : 'Rules '}
            {blockers.map((n) => (
              <Button
                key={n}
                type="button"
                variant="link"
                className="mx-1"
                onClick={() => {
                  actions.showBlocker(n);
                }}
              >
                #{n + 1}
              </Button>
            ))}
            {blockers.length === 1 ? ' already covers' : ' already cover'} all of this traffic.
            {presetBlocked
              ? ' Overrides run before main LAN presets. Narrow the override or change Existing DSCP.'
              : ' Move this rule above the broader match or narrow the earlier rule.'}
          </Note>
        )}
        {silent !== undefined && silent.kind !== 'absent' && (
          <Note tone="warning" icon={<TriangleAlertIcon />} title={silent.title}>
            {silent.text}{' '}
            {silent.kind === 'route' && (
              <>
                See{' '}
                <Link className="link" {...pageLink('vpn-client')}>
                  Send through a VPN
                </Link>
                .
              </>
            )}
            {silent.kind === 'guest' && (
              <Button
                type="button"
                variant="link"
                onClick={() => {
                  change({ preset: false, matchDscp: 0 });
                }}
              >
                Make it an explicit rule
              </Button>
            )}
            {silent.kind === 'mark' && (
              <Button
                type="button"
                variant="link"
                onClick={() => {
                  change({ matchDscp: undefined });
                }}
              >
                Match any marking
              </Button>
            )}
          </Note>
        )}
        {open && (
          <div
            id={rowId + '-editor'}
            className="grid min-w-0 animate-[mf-fade-in_var(--mf-duration-base)_var(--mf-ease-enter)] gap-4 border-t bg-muted/25 p-3 @min-[45rem]/rules:p-4"
          >
            {!matches && (
              <p className="text-xs text-muted-foreground">
                This edit no longer matches your filters. Collapse the rule to hide it.
              </p>
            )}
            <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-xs tabular">
              {r.enabled && activity !== undefined && (
                <span>
                  Since rules loaded · {formatNumber(activity.hits)} packets ·{' '}
                  {activity.bytes === undefined ? '—' : formatBytes(activity.bytes)}
                </span>
              )}
              {!r.enabled ? (
                <span>Enable this rule and save to check it.</span>
              ) : state === 'Unsaved changes' ? (
                <span>Save or Revert to check this rule.</span>
              ) : (
                <>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={state === 'Paused'}
                    onClick={(e) => {
                      actions.check(i, e.currentTarget, blockers !== undefined);
                    }}
                  >
                    Check rule
                  </Button>
                  {activity !== undefined && (
                    <Button
                      type="button"
                      variant="link"
                      onClick={() => {
                        actions.inspect(i);
                      }}
                    >
                      View matches
                    </Button>
                  )}
                </>
              )}
            </div>
            <RuleFields id={rowId} list={id} rule={r} device={device} change={change} />
            <div className="flex flex-wrap items-center gap-2 border-t pt-3">
              {filtering ? (
                <Button
                  size="sm"
                  type="button"
                  variant="link"
                  className="mr-auto w-full text-xs @min-[38rem]/rules:w-auto"
                  onClick={() => {
                    actions.reveal(i);
                  }}
                >
                  Clear filters to reorder
                </Button>
              ) : (
                <div className="mr-auto grid w-full grid-cols-2 gap-2 @min-[38rem]/rules:w-auto">
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    id={rowId + '-up'}
                    disabled={i === 0}
                    onClick={() => {
                      actions.move(i, -1);
                    }}
                  >
                    <ArrowUpIcon aria-hidden />
                    Move up
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    id={rowId + '-down'}
                    disabled={last}
                    onClick={() => {
                      actions.move(i, 1);
                    }}
                  >
                    <ArrowDownIcon aria-hidden />
                    Move down
                  </Button>
                </div>
              )}
              <Button
                type="button"
                size="sm"
                variant="ghost"
                onClick={() => {
                  actions.savePreset(r);
                }}
              >
                <BookmarkPlusIcon aria-hidden />
                Save as preset
              </Button>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="ml-auto @min-[38rem]/rules:ml-0"
                onClick={() => {
                  actions.remove(i);
                }}
              >
                <Trash2Icon aria-hidden />
                Delete
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                className="w-full @min-[38rem]/rules:w-auto"
                onClick={() => {
                  actions.collapse(i);
                }}
              >
                <ChevronUpIcon aria-hidden />
                Collapse
              </Button>
            </div>
          </div>
        )}
      </fieldset>
    </li>
  );
}, sameRow);
