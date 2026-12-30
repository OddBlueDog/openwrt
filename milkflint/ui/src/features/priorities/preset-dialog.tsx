import { priorityLabel } from './priority-labels';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { DownloadIcon, PlusIcon, UploadIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Sheet, SheetContent } from '@/components/ui/sheet';
import { cn } from '@/lib/utils';
import { Accuracy, PresetMenu } from './preset-menu';
import { descriptionFor, type Entry, initialMenu, type MenuState } from './preset-catalogue';
import { Input } from '@/components/ui/input';
import { PriorityDevicePicker } from './priority-device-picker';
import { anyDevice, ownersOf, type PriorityDevice } from './priority-devices';
import {
  type AppPreset,
  type PriorityRule,
  type Service,
  expandPreset,
  exportPresets,
  importPresets,
  libraryProblem,
  maxImportBytes,
  maxServices,
  portSummary,
  serviceProblem,
} from './priority-presets';
import { PriorityPreview, ServiceFields, SourceChoice } from './priority-service';
import { markingLabel, shadowedRules } from './priority-match';
import { usableOwner } from './priority-eligibility';
import type { EndpointContext } from './priority-context';

export type LibraryView =
  | { page: 'list' }
  | { page: 'edit'; draft: AppPreset; original?: string }
  | { page: 'apply'; item: AppPreset }
  | { page: 'remove'; item: AppPreset }
  | { page: 'import'; items: AppPreset[] };

interface Props {
  view: LibraryView;
  show: (view: LibraryView | undefined) => void;
  rules: PriorityRule[];
  presets: AppPreset[];
  devices: PriorityDevice[];
  setPresets: (items: AppPreset[]) => void;
  addRules: (rules: PriorityRule[]) => void;
  guide: (entry: Entry) => void;
  custom: boolean;
  ignoresMarks: boolean;
  context: EndpointContext;
}

const emptyService: Service = { priority: 'normal', protocol: 'any', ports: '', subnet: '' };

function Summary({ item }: { item: AppPreset }): ReactElement {
  return (
    <div className="grid min-w-0 gap-1">
      <p className="font-medium wrap-anywhere">{descriptionFor(item)?.name ?? item.name}</p>
      {item.services.map((s, i) => (
        <p key={i} className="text-xs wrap-anywhere text-muted-foreground">
          <span className="capitalize">{priorityLabel(s.priority)}</span> ·{' '}
          {s.protocol === 'any' ? tx('priorities', 'presetDialog.anyProtocol') : s.protocol.toUpperCase()} {portSummary(s)}
          {s.subnet !== '' ? ' · ' + s.subnet : ''}
          {s.preset === true
            ? tx('priorities', 'presetDialog.mainLANUnmarkedOnly')
            : s.matchDscp === undefined
              ? ''
              : tx('priorities', 'presetDialog.match') + markingLabel(s.matchDscp)}
        </p>
      ))}
    </div>
  );
}

function Library({
  presets,
  show,
  guide,
  state,
  change,
}: Pick<Props, 'presets' | 'show' | 'guide'> & { state: MenuState; change: (next: MenuState) => void }): ReactElement {
  const file = useRef<HTMLInputElement>(null);
  const [error, setError] = useState<string>();
  const [loading, setLoading] = useState(false);
  const id = useId();
  const download = (items: AppPreset[]): void => {
    try {
      const blob = new Blob([exportPresets(items)], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const link = document.createElement('a');
      link.href = url;
      link.download = 'milkflint-presets.json';
      link.click();
      setTimeout(() => {
        URL.revokeObjectURL(url);
      }, 1000);
      setError(undefined);
    } catch {
      setError(tx('priorities', 'presetDialog.couldNotExportTheSelectedPresets'));
    }
  };
  const read = async (input: File): Promise<void> => {
    setLoading(true);
    try {
      if (input.size > maxImportBytes) {
        setError(tx('priorities', 'presetDialog.chooseAPresetFileUpTo64'));
        return;
      }
      const result = importPresets(await input.text(), presets);
      if (result.value === undefined) setError(result.error);
      else show({ page: 'import', items: result.value });
    } catch {
      setError(tx('priorities', 'presetDialog.couldNotReadThatFileChooseA'));
    } finally {
      setLoading(false);
    }
  };
  return (
    <>
      <DialogHeader className="gap-1">
        <DialogTitle>{tx('priorities', 'page.applicationPresets')}</DialogTitle>
        <DialogDescription>{tx('priorities', 'presetDialog.chooseAGameOrAppThenReview')}</DialogDescription>
      </DialogHeader>
      <Accuracy />
      <PresetMenu
        presets={presets}
        state={state}
        change={change}
        guide={guide}
        choose={(item) => {
          show({ page: 'apply', item });
        }}
        manage={(item, personal) =>
          personal ? (
            <>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => {
                  show({ page: 'edit', draft: item, original: item.name });
                }}
              >
                {tx('priorities', 'presetDialog.edit')}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => {
                  download([item]);
                }}
              >
                {tx('priorities', 'presetDialog.export')}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => {
                  show({ page: 'remove', item });
                }}
              >
                {tx('priorities', 'presetDialog.delete')}
              </Button>
            </>
          ) : (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => {
                show({
                  page: 'edit',
                  draft: {
                    ...item,
                    name: tx('priorities', 'presetDialog.copy', { name: descriptionFor(item)?.name ?? item.name }),
                  },
                });
              }}
            >
              {tx('priorities', 'presetDialog.customise')}
            </Button>
          )
        }
      />
      <div className="grid gap-2 border-t pt-3">
        <div className="flex flex-wrap items-center gap-1">
          <Button
            type="button"
            size="sm"
            onClick={() => {
              show({ page: 'edit', draft: { name: '', services: [emptyService] } });
            }}
          >
            <PlusIcon />
            {tx('priorities', 'presetDialog.newPreset')}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={loading}
            onClick={() => {
              file.current?.click();
            }}
          >
            <UploadIcon />
            {tx('priorities', 'presetDialog.import')}
          </Button>
          <input
            ref={file}
            type="file"
            id={id}
            aria-label={tx('priorities', 'presetDialog.importPresetFile')}
            accept=".json,application/json"
            hidden
            onChange={(event) => {
              const input = event.currentTarget.files?.[0];
              event.currentTarget.value = '';
              if (input !== undefined) void read(input);
            }}
          />
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={presets.length === 0}
            onClick={() => {
              download(presets);
            }}
          >
            <DownloadIcon />
            {tx('priorities', 'presetDialog.exportAll')}
          </Button>
        </div>
        {error !== undefined && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        {presets.length > 0 && (
          <p className="text-xs text-muted-foreground">
            {tx('priorities', 'presetDialog.exportsIncludePersonalNamesPortsAndServer')}
          </p>
        )}
      </div>
    </>
  );
}

function Apply({
  item,
  devices,
  rules,
  addRules,
  show,
  custom,
  ignoresMarks,
  context,
  guide,
}: Pick<Props, 'devices' | 'rules' | 'addRules' | 'show' | 'custom' | 'guide' | 'ignoresMarks' | 'context'> & {
  item: AppPreset;
}): ReactElement {
  const [addresses, setAddresses] = useState('');
  const [selected, setSelected] = useState<string[]>([]);
  const [any, setAny] = useState(false);
  const sources = useMemo(() => (any ? [anyDevice] : selected), [any, selected]);
  const known = useMemo(() => devices.filter((d) => d.ips.some((ip) => usableOwner(ip, context))), [devices, context]);
  const result = useMemo(() => expandPreset(item, sources, rules), [item, sources, rules]);
  const blocked = useMemo(() => {
    if (!result.value) return [];
    const shadows = shadowedRules([...rules, ...result.value], ignoresMarks, ownersOf(devices));
    return [...new Set(result.value.flatMap((_, i) => shadows.get(rules.length + i) ?? []))];
  }, [rules, result, ignoresMarks, devices]);
  const priority = item.services[0]?.priority;
  const details = descriptionFor(item);
  const resumed = rules.filter((r) => r.enabled).length;
  return (
    <>
      <DialogHeader>
        <DialogTitle>{tx('priorities', 'presetDialog.applyPreset')}</DialogTitle>
        <DialogDescription>{tx('priorities', 'presetDialog.eachServiceAddsOneRulePerSource')}</DialogDescription>
      </DialogHeader>
      <div className="rounded-lg border bg-card p-3">
        <Summary item={item} />
        {priority !== undefined && item.services.every((s) => s.priority === priority) && (
          <div className="mt-3">
            <PriorityPreview priority={priority} />
          </div>
        )}
      </div>
      <Accuracy item={item} />
      {details && (
        <Button
          type="button"
          variant="link"
          className="h-auto justify-self-start px-0 text-left whitespace-normal"
          onClick={() => {
            guide(details);
          }}
        >
          {tx('priorities', 'presetDialog.findThisTrafficOnADeviceInstead')}
        </Button>
      )}
      {!custom && resumed > 0 && (
        <p className="text-xs">
          <T
            ns="priorities"
            k="presetDialog.addingARuleTurnsOnCustomRules"
            values={{
              resumed,
              value: tx('priorities', 'presetDialog.ruleWord', { count: resumed }),
            }}
          />
        </p>
      )}
      <SourceChoice any={any} change={setAny} multiple />
      {any ? (
        <p className="text-xs text-muted-foreground">
          {item.services.every((s) => s.preset === true)
            ? tx('priorities', 'presetDialog.appliesToUnmarkedTrafficFromEveryDevice')
            : tx('priorities', 'presetDialog.appliesToAllEligibleDevicesIncludingNew')}
        </p>
      ) : (
        <PriorityDevicePicker
          devices={known}
          selected={selected}
          onSelect={setSelected}
          input={addresses}
          onInput={setAddresses}
        />
      )}
      {result.error !== undefined && sources.length > 0 && (
        <p role="alert" className="text-destructive">
          {result.error}
        </p>
      )}
      {blocked.length > 0 && (
        <p role="status" className="text-warning">
          <T
            ns="priorities"
            k="presetDialog.anEarlierRuleAlreadyCoversSomeOr"
            values={{ value: blocked.map((n) => '#' + String(n + 1)).join(', ') }}
          />
        </p>
      )}
      <DialogFooter className="sticky -bottom-4 border-t bg-popover py-3">
        <Button
          type="button"
          variant="outline"
          onClick={() => {
            show({ page: 'list' });
          }}
        >
          {tx('priorities', 'presetDialog.back')}
        </Button>
        <Button
          type="button"
          className="h-auto min-h-10 whitespace-normal"
          disabled={result.value === undefined || (!any && addresses.trim() !== '')}
          onClick={() => {
            if (result.value !== undefined) {
              addRules(result.value);
              show(undefined);
            }
          }}
        >
          {result.value === undefined
            ? custom
              ? tx('priorities', 'presetDialog.addRules')
              : tx('priorities', 'presetDialog.turnOnCustomRulesAndAdd')
            : tx('priorities', custom ? 'presetDialog.addCount' : 'presetDialog.enableAndAddCount', {
                count: result.value.length,
              })}
        </Button>
      </DialogFooter>
    </>
  );
}

function Edit({
  view,
  show,
  presets,
  setPresets,
}: Pick<Props, 'show' | 'presets' | 'setPresets'> & { view: Extract<LibraryView, { page: 'edit' }> }): ReactElement {
  const id = useId();
  const { draft, original } = view;
  const services = draft.services;
  const item = { ...draft, name: draft.name.trim() };
  const next = original === undefined ? [...presets, item] : presets.map((p) => (p.name === original ? item : p));
  const problem = libraryProblem(next);
  const change = (patch: Partial<AppPreset>): void => {
    show({ ...view, draft: { ...draft, ...patch } });
  };
  return (
    <>
      <DialogHeader>
        <DialogTitle>
          {original === undefined ? tx('priorities', 'presetDialog.newPreset') : tx('priorities', 'presetDialog.editPreset')}
        </DialogTitle>
        <DialogDescription>{tx('priorities', 'presetDialog.setUpOneOrMoreServicesChanges')}</DialogDescription>
      </DialogHeader>
      <div className="grid gap-1">
        <label htmlFor={id}>{tx('priorities', 'presetDialog.presetName')}</label>
        <Input
          id={id}
          maxLength={64}
          value={draft.name}
          onChange={(e) => {
            change({ name: e.target.value });
          }}
        />
      </div>
      {services.map((s, i) => (
        <fieldset key={i} className="grid min-w-0 gap-3 border-t pt-3 sm:grid-cols-2">
          <legend className="pr-2 text-xs font-medium">
            {tx('priorities', 'presetDialog.service')} {i + 1}
          </legend>
          <ServiceFields
            service={s}
            change={(patch) => {
              change({ services: services.map((x, j) => (i === j ? { ...s, ...patch } : x)) });
            }}
          />
          {serviceProblem(s) !== undefined && <p className="text-destructive sm:col-span-2">{serviceProblem(s)}</p>}
          {services.length > 1 && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="justify-self-start"
              onClick={() => {
                change({ services: services.filter((_, j) => j !== i) });
              }}
            >
              {tx('priorities', 'presetDialog.removeService')}
            </Button>
          )}
        </fieldset>
      ))}
      <Button
        type="button"
        size="sm"
        variant="outline"
        className="justify-self-start"
        disabled={services.length >= maxServices}
        onClick={() => {
          change({ services: [...services, emptyService] });
        }}
      >
        <PlusIcon />
        {tx('priorities', 'presetDialog.addService')}
      </Button>
      {problem !== undefined && item.name !== '' && !services.some((s) => serviceProblem(s) === problem) && (
        <p role="alert" className="text-destructive">
          {problem}
        </p>
      )}
      <DialogFooter>
        <Button
          type="button"
          variant="outline"
          onClick={() => {
            show({ page: 'list' });
          }}
        >
          {tx('common', 'cancel')}
        </Button>
        <Button
          type="button"
          disabled={problem !== undefined}
          onClick={() => {
            setPresets(next);
            show({ page: 'list' });
          }}
        >
          {tx('priorities', 'presetDialog.savePreset')}
        </Button>
      </DialogFooter>
    </>
  );
}

export function PresetDialog(props: Props): ReactElement {
  const { view, show, presets, setPresets } = props;
  const [state, change] = useState(initialMenu);
  const back = (): void => {
    show({ page: 'list' });
  };
  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) show(undefined);
      }}
    >
      <SheetContent key={view.page} className={cn('min-w-0 text-sm', view.page === 'list' && 'sm:max-w-3xl')}>
        <div
          className={cn(
            'min-h-0 min-w-0 gap-3 overflow-y-auto p-4 sm:p-5',
            view.page === 'list' ? 'flex flex-1 flex-col' : 'grid auto-rows-max grid-cols-[minmax(0,1fr)]',
          )}
        >
          {view.page === 'list' && <Library presets={presets} show={show} guide={props.guide} state={state} change={change} />}
          {view.page === 'edit' && <Edit {...props} view={view} />}
          {view.page === 'apply' && <Apply {...props} item={view.item} />}
          {view.page === 'remove' && (
            <>
              <DialogHeader>
                <DialogTitle className="wrap-anywhere">
                  <T ns="priorities" k="presetDialog.delete2" values={{ name: view.item.name }} />
                </DialogTitle>
                <DialogDescription>{tx('priorities', 'presetDialog.rulesCreatedFromThisPresetWillKeep')}</DialogDescription>
              </DialogHeader>
              <DialogFooter>
                <Button type="button" variant="outline" onClick={back}>
                  {tx('common', 'cancel')}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  onClick={() => {
                    setPresets(presets.filter((p) => p.name !== view.item.name));
                    back();
                  }}
                >
                  {tx('priorities', 'presetDialog.deletePreset')}
                </Button>
              </DialogFooter>
            </>
          )}
          {view.page === 'import' && (
            <>
              <DialogHeader>
                <DialogTitle>{tx('priorities', 'presetDialog.reviewImportedPresets')}</DialogTitle>
                <DialogDescription>
                  {tx('priorities', 'presetDialog.existingPresetsStayUnchangedIdenticalCopiesAre')}
                </DialogDescription>
              </DialogHeader>
              {view.items.map((p) => (
                <Summary key={p.name} item={p} />
              ))}
              <DialogFooter>
                <Button type="button" variant="outline" onClick={back}>
                  {tx('common', 'cancel')}
                </Button>
                <Button
                  type="button"
                  onClick={() => {
                    setPresets([...presets, ...view.items]);
                    back();
                  }}
                >
                  <T
                    ns="priorities"
                    k="presetDialog.import2"
                    values={{
                      value:
                        view.items.length === 1
                          ? tx('priorities', 'presetDialog.preset')
                          : tx('priorities', 'presetDialog.presets'),
                    }}
                  />
                </Button>
              </DialogFooter>
            </>
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
}
