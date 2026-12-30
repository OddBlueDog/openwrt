import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { DownloadIcon, PlusIcon, UploadIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { EditorSheet } from '@/components/editor-sheet';
import { Button } from '@/components/ui/button';
import { Badge } from '@/components/ui/badge';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { useApply } from '@/hooks/use-apply';
import { errorMessage } from '@/lib/utils';
import { SwitchRow } from '../firewall/parts';
import { type ClientsData, loadClients } from './api';
import { maxBytes, planReservations, readReservations, type Reservation } from './import';
import { rangeText } from './reservations';

export function ReservationActions({
  data,
  disabled = false,
  full = false,
}: {
  data: ClientsData;
  disabled?: boolean;
  full?: boolean;
}): ReactElement {
  const [open, setOpen] = useState<'import' | 'add'>();
  const rows = data.devices.flatMap((d) => d.fixed.map((ip) => ({ mac: d.mac, ip, name: d.name ?? '' })));
  return (
    <>
      {full && rows.length > 0 && (
        <Button size="sm" variant="ghost" asChild>
          <a
            download="milkflint-reservations.json"
            href={'data:application/json;charset=utf-8,' + encodeURIComponent(JSON.stringify(rows, null, 2))}
          >
            <DownloadIcon />
            {tx('clients', 'reservationActions.export')}
          </a>
        </Button>
      )}
      <Button
        variant="outline"
        size="sm"
        disabled={disabled}
        onClick={() => {
          setOpen('import');
        }}
      >
        <UploadIcon />
        {tx('clients', 'reservationActions.importReservations')}
      </Button>
      {full && (
        <Button
          size="sm"
          disabled={disabled}
          onClick={() => {
            setOpen('add');
          }}
        >
          <PlusIcon />
          {tx('clients', 'reservationActions.addReservation')}
        </Button>
      )}
      {open !== undefined && (
        <ReservationSheet
          data={data}
          bulk={open === 'import'}
          onClose={() => {
            setOpen(undefined);
          }}
        />
      )}
    </>
  );
}

export function ReservationSheet({
  data,
  bulk = false,
  initial,
  onClose,
}: {
  data: ClientsData;
  bulk?: boolean;
  initial?: Reservation;
  onClose: () => void;
}): ReactElement {
  const [row, setRow] = useState(initial ?? { mac: '', ip: '', name: '' });
  const [text, setText] = useState('');
  const [excluded, setExcluded] = useState<Set<number>>(new Set());
  const [replace, setReplace] = useState(false);
  const [error, setError] = useState('');
  const [checking, setChecking] = useState(false);
  const { state, apply } = useApply();
  const busy = checking || state.phase === 'applying';
  const parsed = useMemo(() => {
    try {
      return { rows: bulk ? readReservations(text) : [row], error: '' };
    } catch (e) {
      return { rows: [], error: errorMessage(e) };
    }
  }, [bulk, row, text]);
  const plan = useMemo(() => planReservations(parsed.rows, data, replace, excluded), [parsed, data, replace, excluded]);
  const skipped = plan.preview.length - plan.count;
  const submit = async () => {
    setChecking(true);
    setError('');
    try {
      const live = planReservations(parsed.rows, await loadClients(), replace, excluded);
      if (JSON.stringify(live) !== JSON.stringify(plan)) {
        setError(tx('clients', 'reservationActions.addressesChangedWhileYouWereEditingReview'));
        return;
      }
      const result = await apply(live.changes, {
        note: tx('clients', 'reservationActions.devicesGetTheirReservedAddressesAtTheir'),
      });
      if (result.phase === 'done') onClose();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setChecking(false);
    }
  };
  return (
    <EditorSheet
      title={bulk ? tx('clients', 'reservationActions.importReservations') : tx('clients', 'reservationActions.reserveAnAddress')}
      description={
        bulk
          ? tx('clients', 'reservationActions.chooseAGLINetOrOpenWrtDHCP')
          : tx('clients', 'reservationActions.theDeviceGetsThisAddressTheNext')
      }
      onClose={() => {
        if (!busy) onClose();
      }}
      actions={
        <>
          <Button variant="ghost" disabled={busy} onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={busy || plan.count === 0} onClick={() => void submit()}>
            {busy
              ? tx('clients', 'reservationActions.saving')
              : bulk
                ? tx('clients', 'reservationActions.import') + String(plan.count)
                : tx('common', 'saveApply')}
          </Button>
        </>
      }
    >
      <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4 px-6 py-5 text-sm">
        {bulk ? (
          <>
            <label htmlFor="reserve-file" className="grid gap-2 font-medium">
              {tx('clients', 'reservationActions.reservationFile')}
              <Input
                id="reserve-file"
                type="file"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  if (!file) return;
                  setText('');
                  setExcluded(new Set());
                  setReplace(false);
                  setError('');
                  if (file.size > maxBytes) {
                    setError(tx('clients', 'import.chooseAFileUnder1MB'));
                    return;
                  }
                  setChecking(true);
                  void file
                    .text()
                    .then(setText)
                    .catch((err: unknown) => {
                      setError(errorMessage(err));
                    })
                    .finally(() => {
                      setChecking(false);
                    });
                }}
              />
            </label>
            <label htmlFor="reserve-text" className="grid gap-2">
              {tx('clients', 'reservationActions.orPasteReservations')}
              <Textarea
                id="reserve-text"
                rows={4}
                className="font-mono text-xs"
                value={text}
                placeholder={'mac,ip,name\n02:11:22:33:44:55,192.168.1.30,printer'}
                onChange={(e) => {
                  setText(e.target.value);
                  setExcluded(new Set());
                  setReplace(false);
                  setError('');
                }}
              />
            </label>
            <p className="text-xs text-muted-foreground">{tx('clients', 'reservationActions.fromABackupExtractEtcConfigDhcp')}</p>
          </>
        ) : (
          <>
            {(['mac', 'ip', 'name'] as const).map((k) => (
              <label key={k} className="grid gap-1.5 font-medium">
                {
                  {
                    mac: tx('clients', 'reservationActions.mACAddress'),
                    ip: tx('clients', 'copyLabel.Ipv4Address'),
                    name: tx('clients', 'reservationActions.nameOptional'),
                  }[k]
                }
                <Input
                  value={row[k]}
                  autoCapitalize="none"
                  spellCheck={false}
                  onChange={(e) => {
                    setRow({ ...row, [k]: e.target.value });
                    setExcluded(new Set());
                    setReplace(false);
                    setError('');
                  }}
                  placeholder={
                    k === 'mac' ? '02:11:22:33:44:55' : k === 'name' ? tx('clients', 'reservationActions.printer') : undefined
                  }
                />
              </label>
            ))}
          </>
        )}
        <div className="flex flex-wrap gap-2">
          {data.networks.map((n) => (
            <Badge key={n.name} variant="secondary">
              {n.label} · {rangeText(n)}
            </Badge>
          ))}
        </div>
        {parsed.error.length > 0 && (
          <p role="alert" className="text-destructive">
            {parsed.error}
          </p>
        )}
        {(bulk || plan.preview.some((r) => r.action === 'Replace' || r.keptExisting === true)) && (
          <SwitchRow
            id="replace-reservations"
            title={tx('clients', 'reservationActions.replaceExistingReservations')}
            hint={tx('clients', 'reservationActions.onlyForTheSameDeviceOnThe')}
            checked={replace}
            onChange={setReplace}
          />
        )}
        {bulk && plan.preview.length > 0 && (
          <p role="status" className="font-medium tabular">
            <T ns="clients" k="reservationActions.readySkipped" values={{ count: plan.count, skipped }} />
          </p>
        )}
        <ol className="divide-y">
          {plan.preview.map((r) =>
            !bulk && (row.mac.length === 0 || row.ip.length === 0) ? null : (
              <li key={r.index} className="flex items-start justify-between gap-3 py-3">
                {bulk && (r.action === 'Add' || r.action === 'Replace') && (
                  <input
                    type="checkbox"
                    className="mt-1 size-4 shrink-0 accent-primary"
                    checked={!excluded.has(r.index)}
                    aria-label={tx('clients', 'reservationActions.include') + r.ip}
                    onChange={(e) => {
                      const next = new Set(excluded);
                      if (e.target.checked) next.delete(r.index);
                      else next.add(r.index);
                      setExcluded(next);
                    }}
                  />
                )}
                <div className="min-w-0 grow wrap-anywhere">
                  <p className="font-medium">
                    {r.name !== ''
                      ? r.name
                      : r.mac !== ''
                        ? r.mac
                        : tx('clients', 'reservationActions.row') + String(r.index + 1)}
                  </p>
                  <p className="font-mono text-xs wrap-anywhere">
                    {r.ip} {r.name.length > 0 && r.mac}
                  </p>
                  <p className="mt-1 text-xs text-muted-foreground">{r.reason}</p>
                </div>
                <Badge variant={r.action === 'Add' ? 'success' : r.action === 'Unchanged' ? 'outline' : 'warning'}>
                  {excluded.has(r.index) ? tx('clients', 'reservationActions.omit') : tx('clients', `import.action.${r.action}`)}
                </Badge>
              </li>
            ),
          )}
        </ol>
        {error.length > 0 && (
          <p role="alert" className="text-destructive">
            {error}
          </p>
        )}
        <ApplyStatus state={state} />
      </fieldset>
    </EditorSheet>
  );
}
