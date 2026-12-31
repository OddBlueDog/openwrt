import { tx } from '@/i18n/core';
import { macVendor, useMacVendors } from '@/lib/mac-vendor';
import { T } from '@/i18n/react';
import { formatLocale } from '@/i18n/intl';
// Adding or editing a group of devices or a single device on the Device
// control page (and the Firewall page's Block a device): a group's name, the
// devices, when their internet is off (at set times, always, or only when
// paused), Guest Wi-Fi at their times, their own filtering, the apps they're
// kept from and their time limit. Saving writes their
// milkflint section and their firewall rules in one apply; the Firewall
// page shows the same rules. A device only an older rule covers is taken
// over here: its rule goes, and its times become Device control's.
import { isPrivateMac } from '@/lib/api/network';
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { InfoIcon, PlusIcon, SearchIcon, ShieldBanIcon, Trash2Icon, TriangleAlertIcon, XIcon } from 'lucide-react';
import { evaluate, useSelector } from '@tanstack/react-form';
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { EditorSheet } from '@/components/editor-sheet';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Segmented } from '@/components/ui/segmented';
import type { Change, Section } from '@/lib/api/uci';
import { cn, errorMessage } from '@/lib/utils';
import { clientsQueries } from '../clients/queries';
import { enableForRules } from '../dnsfilter/api';
import { chosen as ownChoice, choiceOf, filterOn } from '../dnsfilter/choice';
import { ChoiceFields } from '../dnsfilter/choice-fields';
import { useFilterWrite } from '../dnsfilter/queries';
import type { FirewallConfig } from '../firewall/model';
import { DialogField, ScheduleFields, SwitchRow } from '../firewall/parts';
import { useWed } from '../tuning/use-wed';
import type { AdGuard } from './api';
import { AppsNote, BlocksEditor, LimitFields } from './app-fields';
import { needsFilter, roomError } from './limits-model';
import { Notices } from './notices';
import { isMac } from '../firewall/model';
import {
  DAYS,
  type DeviceRule,
  deviceRuleText,
  newPersonId,
  oldMeaningDiffers,
  type Person,
  personChanges,
  type PersonForm,
  PRESETS,
  scheduleSummary,
  type Window,
  windowError,
  windowOfRule,
  windowText,
} from './model';
import { initialForm, type SheetForm, sheetFieldNames, sheetFormSchema, type When } from './sheet-form';
import { WeekTimeline } from './timeline';
import { type Entry, formSpans } from './view';

/** A device the picker lists. */
export interface PickDevice {
  mac: string;
  name: string | undefined;
  ip: string | undefined;
  online?: boolean;
  /** seconds since it last answered */
  seen?: number | undefined;
  privateMac: boolean;
  guest: boolean;
}

export interface SheetData {
  cfg: FirewallConfig;
  firewall: readonly Section[];
  milkflint: readonly Section[];
  people: readonly Person[];
  devices: readonly PickDevice[];
  guestZones: readonly string[];
  adguard: AdGuard;
  /** DNS intercept on the home network */
  intercept: boolean;
  /** outside encrypted DNS is refused */
  blockDot: boolean;
}

function ago(s: number | undefined): string | undefined {
  if (s === undefined) return undefined;
  if (s < 90) return tx('device-control', 'seen.justNow');
  if (s < 3600) return tx('device-control', 'personSheet.seenMinAgo', { value: String(Math.round(s / 60)) });
  if (s < 2 * 86400) return tx('device-control', 'personSheet.seenHAgo', { value: String(Math.round(s / 3600)) });
  return tx('device-control', 'personSheet.seenDaysAgo', { value: String(Math.round(s / 86400)) });
}

/**
 * The devices as a checklist (one choice for a device on its own), with a
 * search box once there are many. Those chosen when the sheet opened come
 * first, and one typed in by its MAC; a tick or a pick leaves its row where
 * it is.
 */
function DeviceChecklist({
  id,
  devices,
  chosen,
  single,
  takenBy,
  me,
  onChange,
}: {
  id: string;
  devices: readonly PickDevice[];
  chosen: readonly string[];
  single: boolean;
  /** MAC → who else has it */
  takenBy: ReadonlyMap<string, string>;
  me: string | undefined;
  onChange: (macs: string[]) => void;
}): ReactElement {
  const [q, setQ] = useState('');
  const query = q.trim().toLowerCase();
  const vendors = useMacVendors();
  // what the list opened with: a device chosen then, or chosen since but not listed then (typed in), goes first
  const [opened] = useState(() => ({ chosen: new Set(chosen), listed: new Set(devices.map((d) => d.mac)) }));
  const first = (mac: string): boolean => opened.chosen.has(mac) || (chosen.includes(mac) && !opened.listed.has(mac));
  const sorted = [...devices].sort((a, b) => {
    const ca = first(a.mac) ? 0 : 1;
    const cb = first(b.mac) ? 0 : 1;
    if (ca !== cb) return ca - cb;
    if ((a.online ?? false) !== (b.online ?? false)) return a.online === true ? -1 : 1;
    return (a.name ?? a.ip ?? a.mac).localeCompare(b.name ?? b.ip ?? b.mac);
  });
  const shown =
    query === ''
      ? sorted
      : sorted.filter((d) =>
          `${d.name ?? ''} ${d.ip ?? ''} ${d.mac} ${macVendor(d.mac, vendors) ?? ''}`.toLowerCase().includes(query),
        );
  return (
    <div className="grid gap-2">
      {devices.length > 8 && (
        <div className="relative">
          <SearchIcon className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground" />
          <Input
            aria-label={tx('device-control', 'sheet.find')}
            placeholder={tx('device-control', 'sheet.find')}
            className="pl-9"
            value={q}
            onChange={(e) => {
              setQ(e.target.value);
            }}
          />
        </div>
      )}
      <ul
        id={id}
        className="grid max-h-80 gap-px overflow-y-auto rounded-lg border bg-border"
        aria-label={tx('device-control', 'sheet.devices.list')}
      >
        {shown.length === 0 && (
          <li className="bg-card px-3 py-3 text-sm text-muted-foreground">{tx('device-control', 'sheet.devices.noMatch')}</li>
        )}
        {shown.map((d) => {
          const on = chosen.includes(d.mac);
          const other = takenBy.get(d.mac);
          const title = d.name ?? d.ip ?? d.mac;
          const details = [
            d.online === true ? tx('device-control', 'device.online') : ago(d.seen),
            d.ip === title ? undefined : d.ip,
            d.mac === title ? undefined : d.mac,
            d.guest ? tx('device-control', 'device.onGuest') : undefined,
            d.privateMac ? tx('device-control', 'device.privateMac') : macVendor(d.mac, vendors),
            d.mac === me ? tx('device-control', 'device.thisDevice') : undefined,
            other === undefined ? undefined : tx('device-control', 'person.inGroup', { group: other }),
          ].filter((x) => x !== undefined);
          return (
            <li key={d.mac} className="bg-card">
              {/* the box and the dot beside both lines: its name, then online or last seen, address and notes */}
              <label
                className={cn(
                  'grid min-h-12 cursor-pointer grid-cols-[auto_auto_minmax(0,1fr)] items-center gap-x-3 px-3 py-2',
                  other !== undefined && 'cursor-not-allowed opacity-70',
                  on && 'bg-primary-subtle',
                )}
              >
                <input
                  type={single ? 'radio' : 'checkbox'}
                  name={single ? `${id}-device` : undefined}
                  className="row-span-2 size-4 shrink-0 accent-primary"
                  checked={on}
                  disabled={other !== undefined}
                  onChange={(e) => {
                    if (single) onChange([d.mac]);
                    else onChange(e.target.checked ? [...chosen, d.mac] : chosen.filter((m) => m !== d.mac));
                  }}
                />
                <span
                  aria-hidden="true"
                  className={cn(
                    'row-span-2 size-2 shrink-0 rounded-full',
                    d.online === true ? 'bg-success' : 'border border-muted-foreground',
                  )}
                />
                <span className="truncate text-sm font-medium">{title}</span>
                <span className="col-start-3 text-xs break-words text-muted-foreground">{details.join(' · ')}</span>
              </label>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

export function PersonSheet({
  data,
  entry,
  kind,
  me,
  deviceName,
  initialDevices,
  blocking = false,
  onClose,
  onSave,
  onSubmit,
  onDelete,
}: {
  data: SheetData;
  /** a new one's devices to start with (#/device-control/<mac>) */
  initialDevices?: readonly string[] | undefined;
  /** undefined: someone new */
  entry: Entry | undefined;
  /** a group of devices (with a name) or a single device */
  kind: 'person' | 'device';
  /** opened to block a device (the Firewall page's Block a device): says Block, and starts on always */
  blocking?: boolean;
  /** this device's MAC */
  me: string | undefined;
  deviceName: (mac: string) => string | undefined;
  onClose: () => void;
  /** hands the changes over; the caller closes the sheet (the Firewall page's Block a device) */
  onSave?: ((changes: Change[]) => void) | undefined;
  /** applies the changes; the failure's message when that didn't go through (the sheet stays open with it) */
  onSubmit?: ((changes: Change[]) => Promise<string | undefined>) | undefined;
  onDelete?: (() => void) | undefined;
}): ReactElement {
  const id = useId();
  // a device on its own: one device, named by it
  const single =
    entry === undefined
      ? kind === 'device'
      : entry.person !== undefined
        ? entry.person.name === undefined
        : entry.macs.length === 1;
  // what it opened with: the form's saved settings
  const [start] = useState<SheetForm>(() => {
    const first = initialForm(entry, single ? 'device' : 'person', blocking, data.milkflint);
    return entry === undefined && initialDevices !== undefined ? { ...first, devices: [...initialDevices] } : first;
  });
  const schema = useMemo(() => sheetFormSchema(single), [single]);
  const [failed, setFailed] = useState<string>();
  const filter = useFilterWrite();
  const settings = useSettingsForm({
    schema,
    saved: start,
    onSave: async (values) => {
      setFailed(undefined);
      // before the rest: the router may refuse, and then nothing is saved
      if (values.turnOn && canTurnOn(values)) {
        try {
          await filter.mutateAsync(enableForRules);
        } catch (err) {
          setFailed(errorMessage(err));
          return;
        }
      }
      const changes = changesOf(values);
      if (onSubmit !== undefined) setFailed(await onSubmit(changes));
      else onSave?.(changes);
    },
  });
  const { form } = settings;
  const f = useFormValues(form);
  const submitting = useSelector(form.store, (x) => x.isSubmitting);
  // the sheet's own controls change the form through this, a field at a time
  const setF = (update: (x: SheetForm) => SheetForm): void => {
    const current = form.store.state.values;
    const next = update(current);
    for (const key of sheetFieldNames) {
      if (!evaluate(current[key], next[key])) form.setFieldValue(key, next[key]);
    }
  };
  const isNew = entry === undefined;
  const filtered = filterOn(data.milkflint);
  const taking = entry !== undefined && entry.person === undefined;
  const wed = useWed();

  const takenBy = useMemo(() => {
    const m = new Map<string, string>();
    for (const p of data.people) {
      if (p.id === entry?.person?.id) continue;
      for (const d of p.devices) m.set(d, p.name ?? deviceName(d) ?? d);
    }
    return m;
  }, [data.people, entry, deviceName]);

  // devices typed in by MAC (not on the network now) are listed too
  const known = new Set(data.devices.map((d) => d.mac));
  const listed: PickDevice[] = [
    ...data.devices,
    ...f.devices
      .filter((m) => !known.has(m))
      .map((mac) => ({
        mac,
        name: deviceName(mac),
        ip: undefined,
        privateMac: isPrivateMac(mac),
        guest: false,
      })),
  ];

  const manual = f.manual.trim().toLowerCase();
  const manualError =
    manual === ''
      ? undefined
      : !isMac(manual)
        ? tx('device-control', 'sheet.manual.invalid')
        : takenBy.has(manual)
          ? tx('device-control', 'personSheet.itsInAlready', { value: takenBy.get(manual) ?? '' })
          : undefined;

  // the checks as they stand: the first one to fix holds the save back
  const errors = formErrors(schema, f);
  const nameError = errors['name'];
  const devicesError = errors['devices'];
  const appsWanted = f.blocks.length > 0 || (f.limit.on && f.limit.then === 'apps');
  const room = roomError(data.milkflint, entry?.person?.id ?? '', ownChoice(choiceOf(f)) || appsWanted);
  const blocked = nameError ?? devicesError ?? Object.values(errors)[0] ?? room;
  // while AdGuard Home is on it has the DNS: it can do SafeSearch, and Filtered Milk has to stay off
  function canTurnOn(x: SheetForm): boolean {
    return !filtered && data.adguard !== 'on' && needsFilter(x.blocks, x.limit, x.safeSearch);
  }

  const personFormOf = (x: SheetForm): PersonForm => ({
    name: single ? undefined : x.name.trim(),
    devices: x.devices,
    windows: x.when === 'times' ? x.windows : [],
    always: x.when === 'always',
    ...choiceOf(x),
    guest: x.guest && x.when === 'times',
    blocks: x.blocks,
    limit: x.limit,
  });
  const personForm = personFormOf(f);
  const preview = formSpans(personForm.windows, personForm.always);

  function changesOf(x: SheetForm): Change[] {
    const taken = new Set([...data.firewall, ...data.milkflint].map((s) => s['.name']));
    const pid = entry?.person?.id ?? newPersonId(taken);
    const ctx = { cfg: data.cfg, firewall: data.firewall, milkflint: data.milkflint, deviceName };
    return [
      // older rules taken over go first, so the new rules never sit beside them
      ...x.takeOver.map((section): Change => ({ op: 'delete', config: 'firewall', section })),
      ...personChanges(pid, personFormOf(x), ctx),
    ];
  }

  const olderOfPerson: DeviceRule[] = entry?.person === undefined ? [] : entry.older;
  const privateOnes = f.devices.filter((m) => listed.find((d) => d.mac === m)?.privateMac === true);
  // those behind a Wi-Fi repeater, as All devices finds them, read once
  const seen = useQuery({ ...clientsQueries.devices(), refetchInterval: false }).data?.devices ?? [];
  const behind = seen.filter((d) => d.behind !== undefined && f.devices.includes(d.mac));
  const changedMeaning = taking ? entry.older.filter(oldMeaningDiffers) : [];
  const title = isNew
    ? single
      ? blocking
        ? tx('device-control', 'sheet.title.block')
        : tx('device-control', 'add.device')
      : tx('device-control', 'add.group')
    : tx('device-control', 'personSheet.edit', { title: entry.title });

  return (
    <EditorSheet
      title={title}
      description={single ? tx('device-control', 'sheet.description.device') : tx('device-control', 'sheet.description.group')}
      onClose={onClose}
      status={
        <>
          {onDelete !== undefined && (
            <Button variant="ghost" className="text-destructive" onClick={onDelete}>
              <Trash2Icon /> {tx('device-control', 'delete.action')}
            </Button>
          )}
          {failed !== undefined ? (
            <span role="alert" className="text-xs font-medium text-destructive">
              {failed}
            </span>
          ) : (
            blocked !== undefined &&
            blocked !== devicesError &&
            blocked !== nameError && <span className="text-xs text-muted-foreground">{blocked}</span>
          )}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={blocked !== undefined || submitting} onClick={settings.save}>
            {isNew && single && blocking ? <ShieldBanIcon /> : null}
            {isNew
              ? single && blocking
                ? tx('device-control', 'sheet.block')
                : tx('device-control', 'sheet.add')
              : tx('common', 'save')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-6 px-6 py-5">
        {taking && (
          <Note tone="info" icon={<InfoIcon />} title={tx('device-control', 'sheet.takeOver.title')}>
            {tx('device-control', 'sheet.takeOver.body')}
            {changedMeaning.length > 0 &&
              tx('device-control', 'personSheet.overMidnightTheDaysNowMeanThe', {
                value: changedMeaning.map(deviceRuleText).join('; '),
              })}
          </Note>
        )}

        {!single && (
          <DialogField
            id={`${id}-name`}
            label={tx('device-control', 'sheet.name.label')}
            error={f.name === '' ? undefined : nameError}
          >
            <Input
              id={`${id}-name`}
              value={f.name}
              maxLength={32}
              autoComplete="off"
              placeholder={tx('device-control', 'sheet.name.placeholder')}
              onChange={(e) => {
                setF((x) => ({ ...x, name: e.target.value }));
              }}
            />
          </DialogField>
        )}

        <div className="grid gap-2">
          <Label htmlFor={`${id}-devices`}>
            {single ? tx('device-control', 'sheet.device.label') : tx('device-control', 'sheet.devices.list')}
          </Label>
          <DeviceChecklist
            id={`${id}-devices`}
            devices={listed}
            chosen={f.devices}
            single={single}
            takenBy={takenBy}
            me={me}
            onChange={(devices) => {
              setF((x) => ({ ...x, devices }));
            }}
          />
          <div className="flex flex-wrap items-start gap-2">
            <Input
              aria-label={tx('device-control', 'sheet.manual.label')}
              className="w-56 font-mono"
              placeholder={tx('device-control', 'sheet.manual.placeholder')}
              value={f.manual}
              aria-invalid={manualError !== undefined}
              onChange={(e) => {
                setF((x) => ({ ...x, manual: e.target.value }));
              }}
            />
            <Button
              variant="outline"
              disabled={manual === '' || manualError !== undefined}
              onClick={() => {
                setF((x) => ({ ...x, devices: single ? [manual] : [...new Set([...x.devices, manual])], manual: '' }));
              }}
            >
              <PlusIcon /> {tx('device-control', 'sheet.add')}
            </Button>
          </div>
          {manualError !== undefined && <p className="text-xs font-medium text-destructive">{manualError}</p>}
          {privateOnes.length > 0 && (
            <p className="text-xs text-muted-foreground">
              <T
                ns="device-control"
                k="personSheet.keptOnYourNetworkButNewOn"
                values={{
                  value: new Intl.ListFormat(formatLocale()).format(privateOnes.map((m) => deviceName(m) ?? m)),
                  value2:
                    privateOnes.length === 1
                      ? tx('device-control', 'personSheet.usesAPrivateWiFiAddress')
                      : tx('device-control', 'personSheet.usePrivateWiFiAddresses'),
                }}
              />
            </p>
          )}
          {behind.map((d) => (
            <Note key={d.mac} tone="warning" icon={<TriangleAlertIcon />}>
              {tx('device-control', 'sheet.behind', {
                device: d.name ?? d.mac,
                name: d.behind?.name ?? d.behind?.mac ?? '',
              })}
            </Note>
          ))}
          {me !== undefined && f.devices.includes(me) && (
            <Note tone="warning" icon={<TriangleAlertIcon />}>
              {tx('device-control', 'sheet.me')}
            </Note>
          )}
        </div>

        <div className="grid gap-3">
          <span className="text-sm font-medium" id={`${id}-when`}>
            {tx('device-control', 'sheet.when.label')}
          </span>
          <Segmented<When>
            label={tx('device-control', 'sheet.when.label')}
            value={f.when}
            onChange={(when) => {
              setF((x) => ({ ...x, when }));
            }}
            options={[
              { value: 'times', label: tx('device-control', 'sheet.when.times') },
              { value: 'always', label: tx('device-control', 'sheet.when.always') },
              { value: 'never', label: tx('device-control', 'sheet.when.never') },
            ]}
          />
          {f.when === 'times' && (
            <>
              <div className="flex flex-wrap gap-2" role="group" aria-label={tx('device-control', 'sheet.presets.label')}>
                {PRESETS.map((p) => (
                  <Button
                    key={p.id}
                    variant="outline"
                    size="sm"
                    title={p.hint}
                    className="h-9"
                    onClick={() => {
                      form.pushFieldValue('windows', { ...p.window, days: [...p.window.days] });
                    }}
                  >
                    <PlusIcon /> {p.window.label}
                  </Button>
                ))}
                <Button
                  variant="ghost"
                  size="sm"
                  className="h-9"
                  onClick={() => {
                    form.pushFieldValue('windows', {
                      start: '18:00',
                      stop: '19:00',
                      days: [...DAYS],
                      label: tx('device-control', 'sheet.when.label'),
                    });
                  }}
                >
                  <PlusIcon /> {tx('device-control', 'sheet.presets.other')}
                </Button>
              </div>
              {f.windows.length === 0 && (
                <p className="text-sm text-muted-foreground">
                  <T
                    ns="device-control"
                    k="personSheet.startFromBedtimeSchoolNightsSchoolHours"
                    values={{ value: PRESETS[0]?.hint }}
                  />
                </p>
              )}
              <ol className="grid gap-3">
                {f.windows.map((w, i) => (
                  <li key={i} className="grid gap-2">
                    <div className="flex items-center justify-between gap-2">
                      <span className="text-sm">
                        <span className="font-medium">{w.label}</span>
                        <span className="text-muted-foreground"> · {windowError(w) === undefined ? windowText(w) : '…'}</span>
                      </span>
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label={tx('device-control', 'personSheet.remove', { label: w.label })}
                        onClick={() => {
                          void form.removeFieldValue('windows', i);
                        }}
                      >
                        <XIcon />
                      </Button>
                    </div>
                    <ScheduleFields
                      id={`${id}-w${String(i)}`}
                      nights
                      value={w}
                      error={windowError(w)}
                      onChange={(s) => {
                        void form.replaceFieldValue('windows', i, {
                          ...w,
                          start: s.start,
                          stop: s.stop,
                          days: s.days as Window['days'],
                        });
                      }}
                    />
                  </li>
                ))}
              </ol>
            </>
          )}
          {f.when === 'never' && <p className="text-sm text-muted-foreground">{tx('device-control', 'sheet.never')}</p>}
          <div className="grid gap-2 rounded-lg bg-muted/50 p-3">
            <p className="text-sm font-medium">{scheduleSummary(personForm.windows, personForm.always)}</p>
            <WeekTimeline spans={preview} label={tx('device-control', 'sheet.week')} />
          </div>
          {olderOfPerson.length > 0 && (
            <div className="grid gap-2">
              {olderOfPerson.map((r) => {
                const w = windowOfRule(r);
                const taken = f.takeOver.includes(r.section);
                return (
                  <Note key={r.section} tone="info" icon={<InfoIcon />} title={tx('device-control', 'sheet.older.title')}>
                    <span>
                      {r.name ?? r.section}: {deviceRuleText(r)}.{' '}
                      {taken ? tx('device-control', 'personSheet.itGoesWhenYouSave') : ''}
                    </span>
                    {!taken && (
                      <Button
                        variant="outline"
                        size="sm"
                        className="mt-1 w-fit"
                        onClick={() => {
                          setF((x) => ({
                            ...x,
                            takeOver: [...x.takeOver, r.section],
                            ...(w === undefined ? { when: 'always' } : { when: 'times', windows: [...x.windows, w] }),
                          }));
                        }}
                      >
                        {tx('device-control', 'sheet.older.takeOver')}
                      </Button>
                    )}
                  </Note>
                );
              })}
            </div>
          )}
        </div>

        {data.guestZones.length > 0 && f.when === 'times' && (
          <SwitchRow
            id={`${id}-guest`}
            checked={f.guest}
            onChange={(guest) => {
              setF((x) => ({ ...x, guest }));
            }}
            title={tx('device-control', 'sheet.guest.title')}
            hint={tx('device-control', 'sheet.guest.hint')}
          />
        )}

        <div className="grid gap-2">
          <ChoiceFields
            id={`${id}-choice`}
            value={choiceOf(f)}
            onChange={(choice) => {
              setF((x) => ({ ...x, ...choice }));
            }}
            safeHint={tx(
              'device-control',
              filtered
                ? 'personSheet.safeByFilteredMilk'
                : data.adguard === 'on'
                  ? 'personSheet.googleBingDuckDuckGoAndYouTubeForThrough'
                  : 'personSheet.safeNeedsAFilter',
              { who: single ? 'device' : 'group' },
            )}
          />
          {!filtered && ownChoice({ ...choiceOf(f), safeSearch: false }) && (
            <p className="text-xs text-muted-foreground">
              {tx('device-control', 'personSheet.filteringNeedsFilteredMilk')}{' '}
              <Link {...pageLink('dnsfilter')} className="link underline-offset-4">
                {tx('dnsfilter', 'page.filteredMilk')}
              </Link>
              .
            </p>
          )}
          {f.safeSearch && !filtered && data.adguard !== 'on' && (
            <p className="text-xs text-muted-foreground">
              {tx('device-control', 'personSheet.withoutAdGuardHomeAFamilyDNSServer')}{' '}
              <Link {...pageLink('dns')} className="link underline-offset-4">
                DNS
              </Link>
              {data.adguard === 'off' && (
                <>
                  {' '}
                  {tx('device-control', 'personSheet.or')}{' '}
                  <Link {...pageLink('adguardhome')} className="link underline-offset-4">
                    {tx('device-control', 'personSheet.turnOnAdGuardHome')}
                  </Link>
                </>
              )}
              .
            </p>
          )}
        </div>

        <div className="grid gap-3">
          <span className="text-sm font-medium">{tx('device-control', 'apps.title')}</span>
          <BlocksEditor
            blocks={f.blocks}
            onChange={(blocks) => {
              setF((x) => ({ ...x, blocks }));
            }}
          />
        </div>

        <LimitFields
          value={f.limit}
          onChange={(limit) => {
            setF((x) => ({ ...x, limit }));
          }}
        />
        {/* the block editor has said it when it has any */}
        {appsWanted && f.blocks.length === 0 && <AppsNote />}

        {canTurnOn(f) && (
          <SwitchRow
            id={`${id}-filter`}
            boxed
            checked={f.turnOn}
            onChange={(turnOn) => {
              setF((x) => ({ ...x, turnOn }));
            }}
            title={tx('device-control', 'filterOffer.title')}
            hint={tx('device-control', 'filterOffer.hint')}
          />
        )}
        {appsWanted && (data.adguard === 'on' || (!filtered && !f.turnOn)) && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {tx('device-control', 'apps.notInForce')}
          </Note>
        )}
        {room !== undefined && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {room}
          </Note>
        )}
        <Notices
          facts={{
            apps: appsWanted,
            safeSearch: f.safeSearch,
            counted: f.limit.on && f.limit.count === 'active',
            limited: f.limit.on,
            intercept: data.intercept,
            blockDot: data.blockDot,
            wed: wed.on,
          }}
        />
      </div>
    </EditorSheet>
  );
}
