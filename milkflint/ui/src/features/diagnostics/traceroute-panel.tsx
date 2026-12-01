// Traceroute tool: maps each network hop from the router to a destination over
// IPv4 or IPv6, parsing the output into a responsive hop-by-hop table alongside
// the raw command output.
import { LoaderCircleIcon, PlayIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type SyntheticEvent, useId, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Segmented } from '@/components/ui/segmented';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { errorMessage } from '@/lib/utils';
import type { AddressFamily, DiagnosticsCapabilities } from './api';
import { CommandOutput } from './command-output';
import {
  ADDRESS_FAMILY_OPTIONS,
  parseTracerouteOutput,
  type QuickTarget,
  resolveAddressFamily,
  type SourceDevice,
  type TracerouteHop,
  validateHost,
} from './model';
import { useTraceroute } from './queries';

const AUTO_DEVICE = 'auto';
const HOP_LIMITS = ['10', '20', '30'] as const;
const WAIT_OPTIONS = ['1', '2', '3'] as const;

const hopColumns: readonly Column<TracerouteHop>[] = [
  {
    label: 'Hop',
    cell: (h) => h.hop,
    className: 'w-14 text-right text-muted-foreground tabular',
  },
  {
    label: 'Host / IP',
    cell: (h) =>
      h.timedOut ? (
        <span className="text-muted-foreground">No reply (*)</span>
      ) : (
        <span className="flex min-w-0 flex-col">
          {h.host !== undefined && <span className="truncate font-mono text-xs font-medium">{h.host}</span>}
          {h.ip !== undefined && (
            <span className={h.host !== undefined ? 'font-mono text-xs text-muted-foreground' : 'font-mono text-xs font-medium'}>
              {h.ip}
            </span>
          )}
        </span>
      ),
    className: 'w-full max-w-0',
  },
  {
    label: 'Round-trip',
    cell: (h) =>
      h.timedOut ? (
        <span className="text-muted-foreground">—</span>
      ) : h.rttsMs.length === 0 ? (
        <span className="text-muted-foreground">—</span>
      ) : (
        <span className="font-medium tabular">{h.rttsMs.map((ms) => `${ms.toFixed(1)} ms`).join(' · ')}</span>
      ),
    className: 'text-right whitespace-nowrap tabular',
  },
  {
    label: 'Note',
    cell: (h) =>
      h.annotation !== undefined ? (
        <Badge variant="warning">{h.annotation}</Badge>
      ) : h.timedOut ? (
        <span className="text-xs text-muted-foreground">Timed out</span>
      ) : (
        <span className="text-xs text-muted-foreground">OK</span>
      ),
    className: 'text-right whitespace-nowrap',
  },
];

export function TraceroutePanel({
  capabilities,
  targets,
  devices,
}: {
  capabilities: DiagnosticsCapabilities;
  targets: readonly QuickTarget[];
  devices: readonly SourceDevice[];
}): ReactElement {
  const [host, setHost] = useState(capabilities.defaults.route);
  const [family, setFamily] = useState<AddressFamily>(() => (capabilities.tools.traceroute ? 'ipv4' : 'ipv6'));
  const [maxHops, setMaxHops] = useState('20');
  const [wait, setWait] = useState('1');
  const [resolve, setResolve] = useState(false);
  const [device, setDevice] = useState(AUTO_DEVICE);
  const activeDevice = device === AUTO_DEVICE || devices.some((d) => d.device === device) ? device : AUTO_DEVICE;
  const [validationError, setValidationError] = useState<string>();
  const traceroute = useTraceroute();
  const id = useId();
  const result = traceroute.data;

  const familyOptions = useMemo(
    () =>
      ADDRESS_FAMILY_OPTIONS.map((o) => ({
        ...o,
        disabled: o.value === 'ipv4' ? !capabilities.tools.traceroute : !capabilities.tools.traceroute6,
      })),
    [capabilities.tools.traceroute, capabilities.tools.traceroute6],
  );

  const nonDefaultSummary = useMemo(() => {
    const changed: string[] = [];
    if (maxHops !== '20') changed.push(`up to ${maxHops} hops`);
    if (wait !== '1') changed.push(`${wait} s wait`);
    if (resolve) changed.push('resolve hostnames');
    if (activeDevice !== AUTO_DEVICE) {
      const match = devices.find((d) => d.device === activeDevice);
      changed.push(`via ${match?.label ?? activeDevice}`);
    }
    return changed.length === 0 ? undefined : changed.join(' · ');
  }, [maxHops, wait, resolve, activeDevice, devices]);

  const parsed = useMemo(
    () => (result === undefined || result.command === '' ? undefined : parseTracerouteOutput(result.stdout, result.stderr)),
    [result],
  );

  const submit = (e: SyntheticEvent<HTMLFormElement>): void => {
    e.preventDefault();
    const err = validateHost(host, false);
    if (err !== undefined) {
      setValidationError(err);
      return;
    }
    setValidationError(undefined);
    const trimmed = host.trim();
    const effectiveFamily = resolveAddressFamily(trimmed, family, capabilities.tools.traceroute, capabilities.tools.traceroute6);
    if (effectiveFamily !== family) setFamily(effectiveFamily);

    traceroute.mutate({
      host: trimmed,
      family: effectiveFamily,
      maxHops: Number(maxHops),
      wait: Number(wait),
      resolve,
      device: activeDevice === AUTO_DEVICE ? undefined : activeDevice,
    });
  };

  return (
    <Card>
      <CardHeading
        title="Traceroute"
        description="Trace each router hop packets cross on the way to a destination and see where delay or drops start."
      />
      <CardContent className="flex flex-col gap-4">
        <form onSubmit={submit} className="flex flex-col gap-3">
          <div className="flex flex-wrap items-end gap-3">
            <div className="flex min-w-52 flex-1 flex-col gap-1.5">
              <Label htmlFor={`${id}-host`}>Destination host or IP</Label>
              <Input
                id={`${id}-host`}
                type="text"
                value={host}
                placeholder="e.g. openwrt.org or 1.1.1.1"
                spellCheck={false}
                autoCapitalize="none"
                autoCorrect="off"
                aria-invalid={validationError !== undefined}
                aria-describedby={validationError !== undefined ? `${id}-error` : undefined}
                onChange={(e) => {
                  const nextVal = e.target.value;
                  setHost(nextVal);
                  if (validationError !== undefined) setValidationError(undefined);
                  setFamily((cur) =>
                    resolveAddressFamily(nextVal, cur, capabilities.tools.traceroute, capabilities.tools.traceroute6),
                  );
                }}
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <span className="text-xs font-medium text-muted-foreground">Protocol</span>
              <Segmented label="Traceroute protocol" value={family} options={familyOptions} onChange={setFamily} />
            </div>

            <Button
              type="submit"
              disabled={traceroute.isPending || (!capabilities.tools.traceroute && !capabilities.tools.traceroute6)}
            >
              {traceroute.isPending ? <LoaderCircleIcon className="animate-spin" aria-hidden /> : <PlayIcon aria-hidden />}
              {traceroute.isPending ? 'Tracing…' : 'Run traceroute'}
            </Button>
          </div>

          {validationError !== undefined && (
            <p id={`${id}-error`} className="text-xs font-medium text-destructive">
              {validationError}
            </p>
          )}

          {targets.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs text-muted-foreground">Quick targets:</span>
              {targets.map((t) => (
                <Button
                  key={t.host}
                  type="button"
                  variant="outline"
                  size="sm"
                  className="h-7 px-2.5 text-xs"
                  onClick={() => {
                    setHost(t.host);
                    setValidationError(undefined);
                    if (t.family === 'ipv6' && capabilities.tools.traceroute6) setFamily('ipv6');
                    else if (t.family === 'ipv4' && capabilities.tools.traceroute) setFamily('ipv4');
                  }}
                >
                  {t.label}
                </Button>
              ))}
            </div>
          )}

          <MoreSettings summary={nonDefaultSummary}>
            <Field id={`${id}-hops`} label="Maximum hops" hint="Stops after this many router hops.">
              <Select value={maxHops} onValueChange={setMaxHops}>
                <SelectTrigger id={`${id}-hops`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {HOP_LIMITS.map((h) => (
                    <SelectItem key={h} value={h}>
                      {h} hops
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field id={`${id}-wait`} label="Wait per hop" hint="Seconds to wait before marking a hop as timed out.">
              <Select value={wait} onValueChange={setWait}>
                <SelectTrigger id={`${id}-wait`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {WAIT_OPTIONS.map((w) => (
                    <SelectItem key={w} value={w}>
                      {w} {w === '1' ? 'second' : 'seconds'}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field
              id={`${id}-resolve`}
              label="Resolve hop hostnames"
              hint="Look up reverse DNS names for each router along the path (slower than numeric addresses)."
            >
              <Switch id={`${id}-resolve`} checked={resolve} onCheckedChange={setResolve} />
            </Field>
            {devices.length > 0 && (
              <Field id={`${id}-device`} label="Source interface" hint="Start the trace from a specific router interface.">
                <Select value={activeDevice} onValueChange={setDevice}>
                  <SelectTrigger id={`${id}-device`}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={AUTO_DEVICE}>Automatic (routing table)</SelectItem>
                    {devices.map((d) => (
                      <SelectItem key={d.device} value={d.device}>
                        {d.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </Field>
            )}
          </MoreSettings>
        </form>

        {traceroute.error !== null && (
          <Note tone="destructive" icon={<TriangleAlertIcon />} title="Traceroute request failed">
            {errorMessage(traceroute.error)}
          </Note>
        )}

        {result !== undefined && (
          <div className="flex flex-col gap-4 border-t pt-4">
            {parsed !== undefined && (
              <>
                <div className="flex flex-wrap items-center gap-x-6 gap-y-2 text-sm">
                  {parsed.reached ? (
                    <Badge variant="success">Destination reached</Badge>
                  ) : parsed.hops.length > 0 ? (
                    <Badge variant="warning">Incomplete path</Badge>
                  ) : (
                    <Badge variant="destructive">No route traced</Badge>
                  )}
                  {parsed.targetIp !== undefined && (
                    <span className="text-muted-foreground">
                      Target <span className="font-mono text-xs font-medium text-foreground">{parsed.targetIp}</span>
                    </span>
                  )}
                  {parsed.hops.length > 0 && (
                    <span className="text-muted-foreground tabular">
                      {parsed.hops.length} {parsed.hops.length === 1 ? 'hop' : 'hops'} ({parsed.respondedCount} answered)
                    </span>
                  )}
                </div>

                {parsed.hops.length > 0 && (
                  <DataTable
                    label="Traceroute hops"
                    columns={hopColumns}
                    rows={parsed.hops}
                    rowKey={(h) => String(h.hop)}
                    empty="No hops recorded."
                    framed={false}
                    wide="sm"
                    card={(h) => (
                      <div className="flex items-center justify-between gap-3 py-2.5 text-sm">
                        <div className="flex min-w-0 items-baseline gap-2.5">
                          <span className="w-6 shrink-0 text-right text-xs text-muted-foreground tabular">{h.hop}</span>
                          <span className="flex min-w-0 flex-col">
                            {h.timedOut ? (
                              <span className="text-muted-foreground">No reply (*)</span>
                            ) : (
                              <>
                                {h.host !== undefined && <span className="truncate font-mono text-xs font-medium">{h.host}</span>}
                                {h.ip !== undefined && (
                                  <span
                                    className={
                                      h.host !== undefined
                                        ? 'font-mono text-xs text-muted-foreground'
                                        : 'font-mono text-xs font-medium'
                                    }
                                  >
                                    {h.ip}
                                  </span>
                                )}
                              </>
                            )}
                          </span>
                        </div>
                        <span className="shrink-0 text-right text-xs font-medium tabular">
                          {h.rttsMs.length > 0 ? h.rttsMs.map((ms) => `${ms.toFixed(1)} ms`).join(' · ') : '—'}
                        </span>
                      </div>
                    )}
                  />
                )}
              </>
            )}

            <CommandOutput result={result} title="Traceroute output" />
          </div>
        )}
      </CardContent>
    </Card>
  );
}
