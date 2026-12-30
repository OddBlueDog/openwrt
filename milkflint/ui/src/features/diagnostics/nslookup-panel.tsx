import { tx } from '@/i18n/core';
// DNS lookup tool (nslookup): queries the router's own resolver or a chosen
// upstream server for A, AAAA, CNAME, MX, NS, TXT, PTR, SOA, SRV or ANY
// records, parsing the answer into a structured table beside raw nslookup text.
import { LoaderCircleIcon, SearchIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type SyntheticEvent, useId, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { errorMessage } from '@/lib/utils';
import { type DiagnosticsCapabilities, DNS_RECORD_TYPES, type DnsRecordType } from './api';
import { CommandOutput } from './command-output';
import {
  DNS_RECORD_OPTIONS,
  type DnsRecord,
  parseNslookupOutput,
  PUBLIC_DNS_PRESETS,
  validateDnsServer,
  validateHost,
} from './model';
import { useNslookup } from './queries';

// Radix Select forbids empty string item values; map DEFAULT <-> '' at the boundary.
const DEFAULT_RECORD = 'DEFAULT';

function toRecordType(value: string): DnsRecordType {
  if (value === DEFAULT_RECORD) return '';
  return DNS_RECORD_TYPES.find((t) => t === value) ?? '';
}

const recordColumns: readonly Column<DnsRecord>[] = [
  {
    get label(): string {
      return tx('diagnostics', 'nslookupPanel.type');
    },
    cell: (r) => <Badge variant="secondary">{r.type}</Badge>,
    className: 'w-24 whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('diagnostics', 'nslookupPanel.name');
    },
    cell: (r) =>
      r.name === undefined ? (
        <span className="text-muted-foreground">—</span>
      ) : (
        <span className="font-mono text-xs">{r.name}</span>
      ),
    className: 'whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('diagnostics', 'nslookupPanel.value');
    },
    cell: (r) => <span className="font-mono text-xs break-all">{r.value}</span>,
    className: 'w-full',
  },
];

export function NslookupPanel({
  capabilities,
  wanDnsServers,
}: {
  capabilities: DiagnosticsCapabilities;
  wanDnsServers: readonly string[];
}): ReactElement {
  const [host, setHost] = useState(capabilities.defaults.dns);
  const [recordType, setRecordType] = useState<string>(DEFAULT_RECORD);
  const [server, setServer] = useState('');
  const [hostError, setHostError] = useState<string>();
  const [serverError, setServerError] = useState<string>();
  const lookup = useNslookup();
  const id = useId();
  const result = lookup.data;

  const serverPresets = useMemo(() => {
    const out: { value: string; label: string }[] = [...PUBLIC_DNS_PRESETS];
    const seen = new Set(out.map((p) => p.value));
    for (const ip of wanDnsServers) {
      if (!seen.has(ip)) {
        seen.add(ip);
        out.splice(1, 0, { value: ip, label: tx('diagnostics', 'nslookupPanel.wANDNS', { ip }) });
      }
    }
    return out;
  }, [wanDnsServers]);

  const parsed = useMemo(
    () => (result === undefined || result.command === '' ? undefined : parseNslookupOutput(result.stdout, result.stderr)),
    [result],
  );

  const submit = (e: SyntheticEvent<HTMLFormElement>): void => {
    e.preventDefault();
    const hErr = validateHost(host, true);
    const sErr = validateDnsServer(server);
    setHostError(hErr);
    setServerError(sErr);
    if (hErr !== undefined || sErr !== undefined) return;

    const trimmedServer = server.trim();
    lookup.mutate({
      host: host.trim(),
      server: trimmedServer === '' ? undefined : trimmedServer,
      recordType: toRecordType(recordType),
    });
  };

  return (
    <Card>
      <CardHeading
        title={tx('diagnostics', 'nslookupPanel.dNSLookup')}
        description={tx('diagnostics', 'nslookupPanel.resolveADomainNameOrReverseLookup')}
      />
      <CardContent className="flex flex-col gap-4">
        <form onSubmit={submit} className="flex flex-col gap-3">
          <div className="flex flex-wrap items-end gap-3">
            <div className="flex min-w-52 flex-1 flex-col gap-1.5">
              <Label htmlFor={`${id}-host`}>{tx('diagnostics', 'nslookupPanel.domainNameOrIPAddress')}</Label>
              <Input
                id={`${id}-host`}
                type="text"
                value={host}
                placeholder={tx('diagnostics', 'nslookupPanel.eGOpenwrtOrgOr11')}
                spellCheck={false}
                autoCapitalize="none"
                autoCorrect="off"
                aria-invalid={hostError !== undefined}
                aria-describedby={hostError !== undefined ? `${id}-host-err` : undefined}
                onChange={(e) => {
                  setHost(e.target.value);
                  if (hostError !== undefined) setHostError(undefined);
                }}
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor={`${id}-type`}>{tx('diagnostics', 'nslookupPanel.recordType')}</Label>
              <Select value={recordType} onValueChange={setRecordType}>
                <SelectTrigger id={`${id}-type`} className="w-52">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {DNS_RECORD_OPTIONS.map((o) => (
                    <SelectItem key={o.value === '' ? DEFAULT_RECORD : o.value} value={o.value === '' ? DEFAULT_RECORD : o.value}>
                      {o.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            <Button type="submit" disabled={lookup.isPending || !capabilities.tools.nslookup}>
              {lookup.isPending ? <LoaderCircleIcon className="animate-spin" aria-hidden /> : <SearchIcon aria-hidden />}
              {lookup.isPending ? tx('diagnostics', 'nslookupPanel.lookingUp') : tx('diagnostics', 'nslookupPanel.lookUp')}
            </Button>
          </div>

          {hostError !== undefined && (
            <p id={`${id}-host-err`} className="text-xs font-medium text-destructive">
              {hostError}
            </p>
          )}

          <div className="flex flex-col gap-2 border-t pt-3">
            <div className="flex flex-wrap items-end gap-3">
              <div className="flex min-w-52 flex-1 flex-col gap-1.5 sm:max-w-sm">
                <Label htmlFor={`${id}-server`}>{tx('diagnostics', 'nslookupPanel.dNSServerOptional')}</Label>
                <Input
                  id={`${id}-server`}
                  type="text"
                  value={server}
                  placeholder={tx('diagnostics', 'nslookupPanel.leaveBlankForTheRoutersResolver')}
                  spellCheck={false}
                  autoCapitalize="none"
                  autoCorrect="off"
                  aria-invalid={serverError !== undefined}
                  aria-describedby={serverError !== undefined ? `${id}-server-err` : undefined}
                  onChange={(e) => {
                    setServer(e.target.value);
                    if (serverError !== undefined) setServerError(undefined);
                  }}
                />
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {serverPresets.map((p) => (
                  <Button
                    key={p.label}
                    type="button"
                    variant={server.trim() === p.value ? 'secondary' : 'outline'}
                    size="sm"
                    aria-pressed={server.trim() === p.value}
                    className="h-7 px-2.5 text-xs"
                    onClick={() => {
                      setServer(p.value);
                      setServerError(undefined);
                    }}
                  >
                    {p.label}
                  </Button>
                ))}
              </div>
            </div>
            {serverError !== undefined && (
              <p id={`${id}-server-err`} className="text-xs font-medium text-destructive">
                {serverError}
              </p>
            )}
          </div>
        </form>

        {lookup.error !== null && (
          <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('diagnostics', 'nslookupPanel.dNSLookupFailed')}>
            {errorMessage(lookup.error)}
          </Note>
        )}

        {result !== undefined && (
          <div className="flex flex-col gap-4 border-t pt-4">
            {parsed !== undefined && (
              <>
                <div className="flex flex-wrap items-center gap-x-6 gap-y-2 text-sm">
                  {parsed.errorHint !== undefined ? (
                    <Badge variant="destructive">{parsed.errorHint}</Badge>
                  ) : parsed.records.length > 0 ? (
                    <Badge variant="success">
                      {parsed.records.length}{' '}
                      {parsed.records.length === 1
                        ? tx('diagnostics', 'nslookupPanel.record')
                        : tx('diagnostics', 'nslookupPanel.records')}
                    </Badge>
                  ) : (
                    <Badge variant="warning">{tx('diagnostics', 'nslookupPanel.noRecordsReturned')}</Badge>
                  )}
                  {parsed.server !== undefined && (
                    <span className="text-muted-foreground">
                      {tx('diagnostics', 'nslookupPanel.server')}{' '}
                      <span className="font-mono text-xs font-medium text-foreground">{parsed.server}</span>
                    </span>
                  )}
                  {parsed.canonicalName !== undefined && (
                    <span className="text-muted-foreground">
                      {tx('diagnostics', 'nslookupPanel.canonical')}{' '}
                      <span className="font-mono text-xs font-medium text-foreground">{parsed.canonicalName}</span>
                    </span>
                  )}
                </div>

                {parsed.records.length > 0 && (
                  <DataTable
                    label={tx('diagnostics', 'nslookupPanel.dNSRecords')}
                    columns={recordColumns}
                    rows={parsed.records}
                    rowKey={(r) => `${r.type}|${r.name ?? ''}|${r.value}`}
                    empty={tx('diagnostics', 'nslookupPanel.emptyNoRecordsReturned')}
                    framed={false}
                    wide="sm"
                  />
                )}
              </>
            )}

            <CommandOutput result={result} title={tx('diagnostics', 'nslookupPanel.nslookupOutput')} />
          </div>
        )}
      </CardContent>
    </Card>
  );
}
