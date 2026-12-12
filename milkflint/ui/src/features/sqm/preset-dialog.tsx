import { DownloadIcon, PlusIcon, UploadIcon } from 'lucide-react';
import { type ReactElement, useId, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { PriorityDevicePicker } from './priority-device-picker';
import { anyDevice, type PriorityDevice } from './priority-devices';
import {
  type AppPreset,
  type PriorityRule,
  type Service,
  builtIns,
  expandPreset,
  exportPresets,
  importPresets,
  league,
  libraryProblem,
  maxImportBytes,
  maxServices,
  portSummary,
  serviceProblem,
} from './priority-presets';
import { ServiceFields, SourceChoice } from './priority-service';
import { markingLabel } from './priority-match';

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
}

const emptyService: Service = { priority: 'normal', protocol: 'any', ports: '', subnet: '' };

function Summary({ item }: { item: AppPreset }): ReactElement {
  return (
    <div className="grid min-w-0 gap-1">
      <p className="font-medium wrap-anywhere">{item.name}</p>
      {item.services.map((s, i) => (
        <p key={i} className="text-xs wrap-anywhere text-muted-foreground">
          <span className="capitalize">{s.priority}</span> · {s.protocol === 'any' ? 'Any protocol' : s.protocol.toUpperCase()}{' '}
          {portSummary(s)}
          {s.subnet !== '' ? ' · ' + s.subnet : ''}
          {s.preset === true
            ? ' · Main LAN, unmarked only'
            : s.matchDscp === undefined
              ? ''
              : ' · Match ' + markingLabel(s.matchDscp)}
        </p>
      ))}
    </div>
  );
}

function Library({ presets, show }: Pick<Props, 'presets' | 'show'>): ReactElement {
  const file = useRef<HTMLInputElement>(null);
  const [search, filter] = useState('');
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
      setError('Could not export the selected presets.');
    }
  };
  const read = async (input: File): Promise<void> => {
    setLoading(true);
    try {
      if (input.size > maxImportBytes) {
        setError('Choose a preset file up to 64 KiB.');
        return;
      }
      const result = importPresets(await input.text(), presets);
      if (result.value === undefined) setError(result.error);
      else show({ page: 'import', items: result.value });
    } catch {
      setError('Could not read that file. Choose a local JSON file.');
    } finally {
      setLoading(false);
    }
  };
  const matches = (item: AppPreset): boolean => item.name.toLowerCase().includes(search.trim().toLowerCase());
  const group = (items: AppPreset[], builtin: boolean): ReactElement | null => {
    const visible = items.filter(matches);
    if (visible.length === 0) return null;
    return (
      <section className="grid min-w-0 gap-1">
        <h4 className="text-xs font-medium text-muted-foreground">{builtin ? 'Built in' : 'My presets'}</h4>
        <div className="divide-y">
          {visible.map((item) => (
            <div key={item.name} className="flex flex-wrap items-center justify-between gap-2 py-3">
              <Summary item={item} />
              <div className="flex flex-wrap items-center gap-1">
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    show({ page: 'apply', item });
                  }}
                >
                  Apply
                </Button>
                {builtin ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      show({ page: 'edit', draft: { ...item, name: item.name + ' copy' } });
                    }}
                  >
                    Customise
                  </Button>
                ) : (
                  <>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      onClick={() => {
                        show({ page: 'edit', draft: item, original: item.name });
                      }}
                    >
                      Edit
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      onClick={() => {
                        download([item]);
                      }}
                    >
                      Export
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      onClick={() => {
                        show({ page: 'remove', item });
                      }}
                    >
                      Delete
                    </Button>
                  </>
                )}
              </div>
            </div>
          ))}
        </div>
      </section>
    );
  };
  return (
    <>
      <DialogHeader>
        <DialogTitle>Application presets</DialogTitle>
        <DialogDescription>
          Apply a preset to create editable rules. Save Smart Queue to keep library changes on this router.
        </DialogDescription>
      </DialogHeader>
      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          size="sm"
          onClick={() => {
            show({ page: 'edit', draft: { name: '', services: [emptyService] } });
          }}
        >
          <PlusIcon />
          New preset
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
          Import
        </Button>
        <input
          ref={file}
          type="file"
          id={id}
          aria-label="Import preset file"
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
          Export all
        </Button>
      </div>
      {error !== undefined && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <Input
        type="search"
        aria-label="Search presets"
        placeholder="Search presets"
        value={search}
        onChange={(e) => {
          filter(e.target.value);
        }}
      />
      {group(presets, false)}
      {group(builtIns, true)}
      {![...presets, ...builtIns].some(matches) && <p>No matching presets.</p>}
      <p className="text-xs text-muted-foreground">
        Exports include personal preset names, ports and destination subnets. Source addresses stay on this router.
      </p>
    </>
  );
}

function Apply({
  item,
  devices,
  rules,
  addRules,
  show,
}: Pick<Props, 'devices' | 'rules' | 'addRules' | 'show'> & { item: AppPreset }): ReactElement {
  const [addresses, setAddresses] = useState('');
  const [selected, setSelected] = useState<string[]>([]);
  const [any, setAny] = useState(false);
  const sources = any ? [anyDevice] : selected;
  const result = expandPreset(item, sources, rules);
  return (
    <>
      <DialogHeader>
        <DialogTitle>Apply preset</DialogTitle>
        <DialogDescription>Each service adds one rule per source. Existing copies are skipped.</DialogDescription>
      </DialogHeader>
      <Summary item={item} />
      {item === league && (
        <p className="text-xs text-muted-foreground">
          Uses Riot’s game client ports. Other applications using these UDP ports can match too.
        </p>
      )}
      <SourceChoice any={any} change={setAny} multiple />
      {any ? (
        <p className="text-xs text-muted-foreground">
          {item.services.every((s) => s.preset === true)
            ? 'Applies to unmarked traffic from every device on the main LAN, including new devices.'
            : 'Applies to all eligible devices, including new devices. Explicit overrides also cover guests.'}
        </p>
      ) : (
        <PriorityDevicePicker
          devices={devices}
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
      <DialogFooter>
        <Button
          type="button"
          variant="outline"
          onClick={() => {
            show({ page: 'list' });
          }}
        >
          Back
        </Button>
        <Button
          type="button"
          disabled={result.value === undefined || (!any && addresses.trim() !== '')}
          onClick={() => {
            if (result.value !== undefined) {
              addRules(result.value);
              show(undefined);
            }
          }}
        >
          {result.value === undefined
            ? 'Add rules'
            : 'Add ' + String(result.value.length) + (result.value.length === 1 ? ' rule' : ' rules')}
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
        <DialogTitle>{original === undefined ? 'New preset' : 'Edit preset'}</DialogTitle>
        <DialogDescription>
          Set up one or more services. Changes to a preset leave previously applied rules alone.
        </DialogDescription>
      </DialogHeader>
      <div className="grid gap-1">
        <label htmlFor={id}>Preset name</label>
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
          <legend className="pr-2 text-xs font-medium">Service {i + 1}</legend>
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
              Remove service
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
        Add service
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
          Cancel
        </Button>
        <Button
          type="button"
          disabled={problem !== undefined}
          onClick={() => {
            setPresets(next);
            show({ page: 'list' });
          }}
        >
          Save preset
        </Button>
      </DialogFooter>
    </>
  );
}

export function PresetDialog(props: Props): ReactElement {
  const { view, show, presets, setPresets } = props;
  const back = (): void => {
    show({ page: 'list' });
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) show(undefined);
      }}
    >
      <DialogContent
        key={view.page}
        className="max-h-[88dvh] grid-cols-[minmax(0,1fr)] overflow-y-auto p-4 text-sm sm:max-w-xl sm:p-6"
      >
        {view.page === 'list' && <Library presets={presets} show={show} />}
        {view.page === 'edit' && <Edit {...props} view={view} />}
        {view.page === 'apply' && <Apply {...props} item={view.item} />}
        {view.page === 'remove' && (
          <>
            <DialogHeader>
              <DialogTitle className="wrap-anywhere">Delete {view.item.name}?</DialogTitle>
              <DialogDescription>Rules created from this preset will keep working.</DialogDescription>
            </DialogHeader>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={back}>
                Cancel
              </Button>
              <Button
                type="button"
                variant="destructive"
                onClick={() => {
                  setPresets(presets.filter((p) => p.name !== view.item.name));
                  back();
                }}
              >
                Delete preset
              </Button>
            </DialogFooter>
          </>
        )}
        {view.page === 'import' && (
          <>
            <DialogHeader>
              <DialogTitle>Review imported presets</DialogTitle>
              <DialogDescription>
                Existing presets stay unchanged. Identical copies are skipped and name conflicts get a number. Importing adds no
                device rules.
              </DialogDescription>
            </DialogHeader>
            {view.items.map((p) => (
              <Summary key={p.name} item={p} />
            ))}
            <DialogFooter>
              <Button type="button" variant="outline" onClick={back}>
                Cancel
              </Button>
              <Button
                type="button"
                onClick={() => {
                  setPresets([...presets, ...view.items]);
                  back();
                }}
              >
                Import {view.items.length === 1 ? 'preset' : 'presets'}
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
