import { useId, useState, type ReactElement } from 'react';
import { SearchSelect } from '@/components/search-select';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { tx } from '@/i18n/core';
import { clientMac } from '@/lib/api/network';
import type { Change } from '@/lib/api/uci';
import { errorMessage } from '@/lib/utils';
import { type ClientsData, type Device, loadClients } from './api';
import { type AddressLine, moveReservation } from './reservations';

export function MoveReservation({
  device,
  line,
  data,
  onClose,
  onSave,
}: {
  device: Device;
  line: AddressLine;
  data: ClientsData;
  onClose: () => void;
  onSave: (changes: Change[]) => void;
}): ReactElement {
  const id = useId();
  const choices = data.devices
    .filter((d) => d.mac !== device.mac)
    .map((d) => ({
      value: d.mac,
      label: [d.name, d.ip, d.mac].filter(Boolean).join(' · '),
    }));
  const [manual, setManual] = useState(choices.length === 0);
  const [target, setTarget] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const mac = clientMac(target);
  const recipient = data.devices.find((d) => d.mac === mac);
  const plan = moveReservation(device.mac, line, mac, data);
  const update = (value: string) => {
    setTarget(value);
    setError('');
  };
  const submit = async () => {
    if (busy || plan.changes.length === 0) return;
    setBusy(true);
    try {
      // Another tab (or LuCI) might have reassigned this address or added
      // a conflicting reservation while the dialog was open.
      const live = moveReservation(device.mac, line, mac, await loadClients());
      // (the warning alone may differ: the old device came or went)
      if (live.error !== plan.error || JSON.stringify(live.changes) !== JSON.stringify(plan.changes)) {
        setError(tx('clients', 'reservationActions.addressesChangedWhileYouWereEditingReview'));
        return;
      }
      onSave(live.changes);
      onClose();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !busy) onClose();
      }}
    >
      <DialogContent className="max-h-[90dvh] overflow-y-auto" showClose={!busy}>
        <DialogHeader>
          <DialogTitle>{tx('clients', 'move.title')}</DialogTitle>
          <DialogDescription>{tx('clients', 'move.help')}</DialogDescription>
        </DialogHeader>
        <div className="grid min-w-0 gap-1 rounded-lg bg-muted p-3 text-sm">
          <span className="font-mono font-medium">{line.ip}</span>
          <span className="wrap-anywhere text-muted-foreground">
            {tx('clients', 'move.from', { device: [device.name, device.mac].filter(Boolean).join(' · ') })}
          </span>
        </div>
        <fieldset className="grid min-w-0 gap-2" disabled={busy}>
          <div className="flex flex-wrap items-center justify-between gap-1">
            <Label htmlFor={id}>{tx('clients', manual ? 'reservationActions.mACAddress' : 'move.to')}</Label>
            {choices.length > 0 && (
              <Button
                type="button"
                size="sm"
                variant="link"
                className="h-auto px-0"
                onClick={() => {
                  setManual(!manual);
                  update('');
                }}
              >
                {tx('clients', manual ? 'move.choose' : 'move.manual')}
              </Button>
            )}
          </div>
          {manual ? (
            <Input
              id={id}
              className="font-mono"
              placeholder="02:11:22:33:44:55"
              autoComplete="off"
              spellCheck={false}
              value={target}
              onChange={(e) => {
                update(e.target.value);
              }}
              aria-invalid={target !== '' && plan.error !== undefined}
            />
          ) : (
            <SearchSelect id={id} options={choices} placeholder={tx('clients', 'move.search')} value={target} onChange={update} />
          )}
          {target !== '' && plan.error !== undefined && (
            <p role="alert" className="text-sm text-destructive">
              {plan.error}
            </p>
          )}
          {plan.changes.length > 0 && (
            <p className="text-sm wrap-anywhere">
              {tx('clients', 'move.summary', { ip: line.ip, device: [recipient?.name, mac].filter(Boolean).join(' · ') })}
            </p>
          )}
          {plan.warning !== undefined && <p className="text-sm text-warning">{plan.warning}</p>}
          {error !== '' && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
        </fieldset>
        <DialogFooter>
          <Button type="button" variant="ghost" disabled={busy} onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button type="button" disabled={busy || plan.changes.length === 0} onClick={() => void submit()}>
            {tx('clients', busy ? 'reservationActions.saving' : 'move.apply')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
