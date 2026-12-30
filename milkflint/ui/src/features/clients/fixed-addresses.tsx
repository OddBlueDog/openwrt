import { tx } from '@/i18n/core';
// A device's fixed addresses in its sheet, under "Always give it the same
// address": a line for each network, named as the other pages name it and
// with its range, the address in a box beside a button that removes it
// and what the line's address means under it
// (what's wrong, a warning, when it applies). Under them, a way to add one
// on a network it has none on yet, the box filled with an address to start
// from. With only the main network, one plain box, as the sheet always had.
import { ArrowRightLeftIcon, PlusIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useEffect, useRef } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { clientMac } from '@/lib/api/network';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { firstError } from '@/lib/form/errors';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import type { ClientsData, Device, Network } from './api';
import type { DeviceForm } from './model';
import {
  type AddressLine,
  example,
  firstLine,
  lineNetwork,
  type LineState,
  lineStates,
  newLineKey,
  othersIn,
  rangeText,
  suggestAddress,
} from './reservations';

type Form = SettingsFormApi<DeviceForm>;

/** What a line is called: its network's name, or (its network gone) the one with DHCP off its address is on, or that it's on none. */
function lineTitle(l: AddressLine, data: ClientsData): { title: string; range: string | undefined } {
  const n = lineNetwork(l, data.networks) ?? data.unserved.find((u) => lineNetwork({ network: '', ip: l.ip }, [u]) !== undefined);
  return n === undefined
    ? { title: tx('clients', 'fixedAddresses.notOnAnyNetworkNow'), range: undefined }
    : { title: n.label, range: rangeText(n) };
}

/** Who else a section shared with other MACs is: their names where the router knows them, else their MACs. */
function sharedWith(l: AddressLine, device: Pick<Device, 'mac' | 'hosts'>, data: ClientsData): string | undefined {
  const host = device.hosts.find((h) => h['.name'] === l.section);
  if (host === undefined) return undefined;
  const others = othersIn(host, device.mac).map((m) => data.devices.find((d) => d.mac === clientMac(m))?.name ?? clientMac(m));
  return others.length === 0 ? undefined : others.join(', ');
}

/** What shows under a line's box: its error once it's worth showing, else a warning, else a note. */
function LineMessage({
  id,
  state,
  error,
  shared,
}: {
  id: string;
  state: LineState;
  error: string | undefined;
  shared: string | undefined;
}): ReactElement | null {
  if (error !== undefined)
    return (
      <p id={id} className="text-xs font-medium text-destructive">
        {error}
      </p>
    );
  if (state.warning !== undefined)
    return (
      <p id={id} className="flex items-start gap-1.5 text-xs text-warning">
        <TriangleAlertIcon className="mt-px size-3.5 shrink-0" aria-hidden="true" />
        <span>{state.warning}</span>
      </p>
    );
  const notes = [
    state.note,
    shared === undefined ? undefined : tx('clients', 'fixedAddresses.sharedWithAsLuCISetItUp', { shared }),
  ].filter((n) => n !== undefined);
  if (notes.length === 0) return null;
  return (
    <p id={id} className="text-xs text-muted-foreground">
      {notes.join(' ')}
    </p>
  );
}

/** One line: its network and range, the box, the remove button, and what it says. */
function Line({
  form,
  index,
  line,
  device,
  data,
  state,
  compact,
  removable,
  onMove,
  onRemove,
}: {
  form: Form;
  index: number;
  line: AddressLine;
  device: Device;
  data: ClientsData;
  state: LineState;
  /** the one box of a router with only the main network: labelled as it always was */
  compact: boolean;
  removable: boolean;
  onMove: ((line: AddressLine) => void) | undefined;
  onRemove: () => void;
}): ReactElement {
  const id = compact ? 'dev-ip' : `dev-ip-${line.key}`;
  const { title, range } = lineTitle(line, data);
  const shared = sharedWith(line, device, data);
  return (
    <form.Field name={`lines[${index}].ip`}>
      {(field) => {
        // an empty box isn't wrong yet, until it's left empty
        const error = line.ip !== '' || field.state.meta.isBlurred ? firstError(field.state.meta.errors) : undefined;
        const said = error !== undefined || state.warning !== undefined || state.note !== undefined || shared !== undefined;
        const described = [...(range === undefined || compact ? [] : [`${id}-range`]), ...(said ? [`${id}-msg`] : [])];
        return (
          <li className="grid content-start gap-1.5">
            <div className="flex min-w-0 flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
              <Label htmlFor={id}>{compact ? tx('clients', 'sheet.ip.label') : title}</Label>
              {!compact && range !== undefined && (
                <span id={`${id}-range`} className="font-mono text-xs text-muted-foreground">
                  {range}
                </span>
              )}
            </div>
            <div className="flex items-center gap-2">
              <Input
                id={id}
                name={field.name}
                className="font-mono"
                inputMode="decimal"
                autoComplete="off"
                spellCheck={false}
                placeholder={compact ? undefined : `e.g. ${example(lineNetwork(line, data.networks) ?? data.networks[0])}`}
                value={field.state.value}
                aria-invalid={error === undefined ? undefined : true}
                aria-describedby={described.length === 0 ? undefined : described.join(' ')}
                data-form={field.form.formId}
                onChange={(e) => {
                  field.handleChange(e.target.value.trim());
                }}
                onBlur={field.handleBlur}
              />
            </div>
            {removable && (
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
                {line.section !== undefined && line.network !== '' && shared === undefined && (
                  <Button
                    type="button"
                    size="sm"
                    variant="link"
                    disabled={!onMove}
                    aria-label={tx('clients', 'move.address', { ip: line.ip })}
                    onClick={() => onMove?.(line)}
                  >
                    <ArrowRightLeftIcon />
                    {tx('clients', 'move.title')}
                  </Button>
                )}
                <Button
                  type="button"
                  size="sm"
                  variant="link"
                  className="text-destructive"
                  aria-label={
                    lineNetwork(line, data.networks) === undefined
                      ? tx('clients', 'fixedAddresses.remove', {
                          value: line.ip === '' ? tx('clients', 'fixedAddresses.thisAddress') : line.ip,
                        })
                      : compact
                        ? tx('clients', 'move.remove')
                        : tx('clients', 'fixedAddresses.removeTheAddressOn', { title })
                  }
                  onClick={onRemove}
                >
                  <Trash2Icon />
                  {tx('clients', 'move.remove')}
                </Button>
              </div>
            )}
            {said && <LineMessage id={`${id}-msg`} state={state} error={error} shared={shared} />}
          </li>
        );
      }}
    </form.Field>
  );
}

/** Add a line for a network it has none on: a button for the one left, else a list of them. */
function AddLine({ free, onAdd }: { free: readonly Network[]; onAdd: (n: Network) => void }): ReactElement | null {
  const picked = useRef(false);
  const only = free[0];
  if (only === undefined) return null;
  if (free.length === 1)
    return (
      <Button
        variant="outline"
        size="sm"
        // a long network name wraps rather than run out of a phone's sheet
        className="h-auto min-h-8 max-w-full self-start py-1.5 text-left whitespace-normal"
        onClick={() => {
          onAdd(only);
        }}
      >
        <PlusIcon /> {tx('clients', 'fixedAddresses.addAnAddressOn')} {only.label}
      </Button>
    );
  return (
    <Select
      value=""
      onValueChange={(name) => {
        const n = free.find((x) => x.name === name);
        if (n === undefined) return;
        picked.current = true;
        onAdd(n);
      }}
    >
      <SelectTrigger
        aria-label={tx('clients', 'fixedAddresses.addAnAddressOnAnotherNetwork')}
        // as an outline button: it adds, it doesn't hold a choice
        className="h-8 w-auto max-w-full gap-1.5 self-start border-rule px-3 font-medium hover:border-input hover:bg-accent data-[placeholder]:text-foreground"
      >
        <PlusIcon className="size-4" aria-hidden="true" />
        <SelectValue placeholder={tx('clients', 'fixedAddresses.addAnAddressOnAnotherNetwork')} />
      </SelectTrigger>
      <SelectContent
        align="start"
        className="w-auto"
        onCloseAutoFocus={(e) => {
          // the new line's box takes the focus
          if (picked.current) e.preventDefault();
          picked.current = false;
        }}
      >
        {free.map((n) => (
          <SelectItem key={n.name} value={n.name}>
            <span className="flex min-w-0 items-baseline gap-2">
              <span className="truncate">{n.label}</span>
              <span className="font-mono text-xs text-muted-foreground">{rangeText(n)}</span>
            </span>
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

/**
 * The device's fixed addresses, a line each, for the form's `lines`. Adding
 * one moves the focus to its box (its address selected, to type over);
 * removing one, to the next line's box.
 */
export function FixedAddresses({
  form,
  lines,
  device,
  data,
  onMove,
}: {
  form: Form;
  lines: readonly AddressLine[];
  onMove: ((line: AddressLine) => void) | undefined;
  device: Device;
  data: ClientsData;
}): ReactElement {
  // the line whose box takes the focus once it's drawn: one just added, or the next after one removed
  const focus = useRef<string>(undefined);
  useEffect(() => {
    if (focus.current === undefined) return;
    // the one box left of a router with only the main network is the plain one
    const box = document.getElementById(`dev-ip-${focus.current}`) ?? document.getElementById('dev-ip');
    focus.current = undefined;
    if (box instanceof HTMLInputElement) {
      box.focus();
      box.select();
    }
  });
  const states = lineStates(device.mac, lines, data, device);
  const compact = data.networks.length === 1 && lines.length <= 1;
  const taken = new Set(lines.map((l) => lineNetwork(l, data.networks)?.name));
  const free = compact ? [] : data.networks.filter((n) => !taken.has(n.name));
  return (
    <form.Field name="lines" mode="array">
      {(list) => (
        <div
          role={compact ? undefined : 'group'}
          aria-label={compact ? undefined : tx('clients', 'fixedAddresses.itsFixedAddresses')}
          // no box round them: in this design a dashed outline means "can't be changed"
          className="flex flex-col gap-4"
        >
          <ul className="flex flex-col gap-4">
            {lines.map((l, i) => (
              <Line
                key={l.key}
                form={form}
                index={i}
                line={l}
                device={device}
                data={data}
                state={states[i] ?? {}}
                compact={compact}
                removable={l.section !== undefined || lines.length > 1}
                onMove={onMove}
                onRemove={() => {
                  const next = lines[i + 1] ?? lines[i - 1];
                  if (next === undefined) {
                    // the last one: no fixed address, the switch off, and a fresh line for when it's on again
                    form.setFieldValue('reserve', false);
                    if (l.section === undefined) form.setFieldValue('lines', [firstLine(device, data)]);
                    document.getElementById('dev-reserve')?.focus();
                    return;
                  }
                  focus.current = next.key;
                  list.removeValue(i);
                }}
              />
            ))}
          </ul>
          {!onMove && lines.some((l) => l.section !== undefined) && (
            <p className="text-xs text-muted-foreground">{tx('clients', 'move.unsaved')}</p>
          )}
          <AddLine
            free={free}
            onAdd={(n) => {
              const key = newLineKey();
              focus.current = key;
              list.pushValue({
                key,
                section: undefined,
                network: n.name,
                ip: suggestAddress(n, device.mac, lines, device, data),
              });
            }}
          />
        </div>
      )}
    </form.Field>
  );
}
