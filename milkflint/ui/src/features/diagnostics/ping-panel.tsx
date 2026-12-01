// Ping tool: IPv4 / IPv6 ICMP reachability and latency check from the router,
// with one-click live targets (WAN gateway, WAN DNS, defaults), optional
// packet count / timeout / size / source interface, structured summary and
// raw output.
import { LoaderCircleIcon, PlayIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type SyntheticEvent, useId, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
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
import { errorMessage } from '@/lib/utils';
import type { AddressFamily, DiagnosticsCapabilities } from './api';
import { CommandOutput } from './command-output';
import {
  ADDRESS_FAMILY_OPTIONS,
  parsePingOutput,
  type PingStatus,
  type QuickTarget,
  resolveAddressFamily,
  type SourceDevice,
  validateHost,
} from './model';
import { usePing } from './queries';

const AUTO_DEVICE = 'auto';
const COUNT_OPTIONS = ['1', '3', '5', '10'] as const;
const TIMEOUT_OPTIONS = ['1', '2', '3', '5'] as const;
const SIZE_OPTIONS = [
  { value: '56', label: '56 bytes (standard)' },
  { value: '64', label: '64 bytes' },
  { value: '512', label: '512 bytes' },
  { value: '1280', label: '1,280 bytes (IPv6 min MTU)' },
  { value: '1472', label: '1,472 bytes (1,500 MTU)' },
] as const;

function pingBadge(status: PingStatus): ReactElement {
  switch (status) {
    case 'reachable':
      return <Badge variant="success">Reachable</Badge>;
    case 'partial':
      return <Badge variant="warning">Packet loss</Badge>;
    case 'unreachable':
      return <Badge variant="destructive">Unreachable</Badge>;
    case 'error':
      return <Badge variant="destructive">Failed</Badge>;
  }
}

function Metric({ label, value, mono = false }: { label: string; value: string; mono?: boolean }): ReactElement {
  return (
    <div className="flex flex-col gap-0.5">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className={mono ? 'font-mono text-sm font-medium' : 'text-sm font-medium tabular'}>{value}</dd>
    </div>
  );
}

export function PingPanel({
  capabilities,
  targets,
  devices,
}: {
  capabilities: DiagnosticsCapabilities;
  targets: readonly QuickTarget[];
  devices: readonly SourceDevice[];
}): ReactElement {
  const [host, setHost] = useState(capabilities.defaults.ping);
  const [family, setFamily] = useState<AddressFamily>(() => (capabilities.tools.ping ? 'ipv4' : 'ipv6'));
  const [count, setCount] = useState('5');
  const [timeout, setTimeoutVal] = useState('1');
  const [size, setSize] = useState('56');
  const [device, setDevice] = useState(AUTO_DEVICE);
  const activeDevice = device === AUTO_DEVICE || devices.some((d) => d.device === device) ? device : AUTO_DEVICE;
  const [validationError, setValidationError] = useState<string>();
  const ping = usePing();
  const id = useId();
  const result = ping.data;

  const familyOptions = useMemo(
    () =>
      ADDRESS_FAMILY_OPTIONS.map((o) => ({
        ...o,
        disabled: o.value === 'ipv4' ? !capabilities.tools.ping : !capabilities.tools.ping6,
      })),
    [capabilities.tools.ping, capabilities.tools.ping6],
  );

  const nonDefaultSummary = useMemo(() => {
    const changed: string[] = [];
    if (count !== '5') changed.push(`${count} packets`);
    if (timeout !== '1') changed.push(`${timeout} s timeout`);
    if (size !== '56') changed.push(`${size} B payload`);
    if (activeDevice !== AUTO_DEVICE) {
      const match = devices.find((d) => d.device === activeDevice);
      changed.push(`via ${match?.label ?? activeDevice}`);
    }
    return changed.length === 0 ? undefined : changed.join(' · ');
  }, [count, timeout, size, activeDevice, devices]);

  const parsed = useMemo(
    () => (result === undefined || result.command === '' ? undefined : parsePingOutput(result.stdout, result.stderr, result.ok)),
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
    const effectiveFamily = resolveAddressFamily(trimmed, family, capabilities.tools.ping, capabilities.tools.ping6);
    if (effectiveFamily !== family) setFamily(effectiveFamily);

    ping.mutate({
      host: trimmed,
      family: effectiveFamily,
      count: Number(count),
      timeout: Number(timeout),
      size: size === '56' ? undefined : Number(size),
      device: activeDevice === AUTO_DEVICE ? undefined : activeDevice,
    });
  };

  return (
    <Card>
      <CardHeading
        title="Ping"
        description="Send ICMP echo packets from the router to measure reachability, packet loss and round-trip latency."
      />
      <CardContent className="flex flex-col gap-4">
        <form onSubmit={submit} className="flex flex-col gap-3">
          <div className="flex flex-wrap items-end gap-3">
            <div className="flex min-w-52 flex-1 flex-col gap-1.5">
              <Label htmlFor={`${id}-host`}>Target host or IP</Label>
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
                  setFamily((cur) => resolveAddressFamily(nextVal, cur, capabilities.tools.ping, capabilities.tools.ping6));
                }}
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <span className="text-xs font-medium text-muted-foreground">Protocol</span>
              <Segmented label="Ping protocol" value={family} options={familyOptions} onChange={setFamily} />
            </div>

            <Button type="submit" disabled={ping.isPending || (!capabilities.tools.ping && !capabilities.tools.ping6)}>
              {ping.isPending ? <LoaderCircleIcon className="animate-spin" aria-hidden /> : <PlayIcon aria-hidden />}
              {ping.isPending ? 'Pinging…' : 'Run ping'}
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
                    if (t.family === 'ipv6' && capabilities.tools.ping6) setFamily('ipv6');
                    else if (t.family === 'ipv4' && capabilities.tools.ping) setFamily('ipv4');
                  }}
                >
                  {t.label}
                </Button>
              ))}
            </div>
          )}

          <MoreSettings summary={nonDefaultSummary}>
            <Field id={`${id}-count`} label="Packets" hint="How many echo requests to send (LuCI uses 5).">
              <Select value={count} onValueChange={setCount}>
                <SelectTrigger id={`${id}-count`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {COUNT_OPTIONS.map((c) => (
                    <SelectItem key={c} value={c}>
                      {c} {c === '1' ? 'packet' : 'packets'}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field id={`${id}-timeout`} label="Timeout per packet" hint="Seconds to wait for each reply before marking it lost.">
              <Select value={timeout} onValueChange={setTimeoutVal}>
                <SelectTrigger id={`${id}-timeout`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {TIMEOUT_OPTIONS.map((t) => (
                    <SelectItem key={t} value={t}>
                      {t} {t === '1' ? 'second' : 'seconds'}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            <Field id={`${id}-size`} label="Payload size" hint="Larger packets help spot MTU or fragmentation issues.">
              <Select value={size} onValueChange={setSize}>
                <SelectTrigger id={`${id}-size`}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {SIZE_OPTIONS.map((s) => (
                    <SelectItem key={s.value} value={s.value}>
                      {s.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </Field>
            {devices.length > 0 && (
              <Field id={`${id}-device`} label="Source interface" hint="Send probes out of a specific router interface.">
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

        {ping.error !== null && (
          <Note tone="destructive" icon={<TriangleAlertIcon />} title="Ping request failed">
            {errorMessage(ping.error)}
          </Note>
        )}

        {result !== undefined && (
          <div className="flex flex-col gap-4 border-t pt-4">
            {parsed !== undefined && (
              <>
                <div className="flex flex-wrap items-center gap-x-6 gap-y-3">
                  {pingBadge(parsed.status)}
                  <dl className="flex flex-wrap gap-x-6 gap-y-2">
                    {parsed.resolvedIp !== undefined && <Metric label="Resolved IP" value={parsed.resolvedIp} mono />}
                    {parsed.transmitted !== undefined && parsed.received !== undefined && (
                      <Metric
                        label="Packets"
                        value={`${String(parsed.received)} / ${String(parsed.transmitted)} received (${String(parsed.lossPercent ?? 0)}% loss)`}
                      />
                    )}
                    {parsed.rtt !== undefined && (
                      <Metric
                        label="Latency (min / avg / max)"
                        value={`${parsed.rtt.min.toFixed(1)} / ${parsed.rtt.avg.toFixed(1)} / ${parsed.rtt.max.toFixed(1)} ms`}
                      />
                    )}
                  </dl>
                </div>

                {parsed.replies.length > 0 && (
                  <div className="flex flex-wrap gap-1.5" aria-label="Per-packet round-trip times">
                    {parsed.replies.map((r, i) => (
                      <span
                        key={`${String(r.seq)}-${String(i)}`}
                        className="inline-flex items-baseline gap-1.5 rounded-md bg-muted px-2.5 py-1 text-xs tabular"
                      >
                        <span className="text-muted-foreground">#{r.seq}</span>
                        <span className="font-medium">{r.timeMs.toFixed(1)} ms</span>
                        {r.ttl !== undefined && <span className="text-muted-foreground">TTL {r.ttl}</span>}
                      </span>
                    ))}
                  </div>
                )}
              </>
            )}

            <CommandOutput result={result} title="Ping output" />
          </div>
        )}
      </CardContent>
    </Card>
  );
}
