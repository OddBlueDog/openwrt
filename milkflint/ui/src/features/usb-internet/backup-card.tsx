// Multi-WAN's card for a modem or tethered phone on the USB port as a second
// connection, and the sheet that sets it up.
import { UsbIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { useSuspenseQuery } from '@tanstack/react-query';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { EditorSheet } from '@/components/editor-sheet';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import { tx } from '@/i18n/core';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { useLive } from '@/lib/query/use-live';
import { firstError } from '@/lib/form/errors';
import { BACKUP, backupChanges, backupOf, canManageBackup, changesLink, removeChanges } from './backup';
import type { UsbConfig } from './api';
import { UsbFields } from './fields';
import { isModem, isUsbInterface, usbForm, usbFormSchema, type UsbForm, type UsbKind, withPlugged } from './model';
import { UsbPanel } from './panel';
import { type ConnectModem, useConnectModem, usbQueries } from './queries';

function Sheet({
  config,
  connect,
  onClose,
  onSave,
}: {
  config: UsbConfig;
  connect: ConnectModem;
  onClose: () => void;
  /** the failure's message when the save didn't go through */
  onSave: (values: UsbForm) => Promise<string | undefined>;
}): ReactElement {
  const status = useLive(usbQueries.status()).data;
  const saved = useMemo(() => withPlugged(usbForm(backupOf(config), null), status), [config, status]);
  const { settings, values, failed, submitting } = useSheetForm({ schema: usbFormSchema, saved, submit: onSave });
  const errors = usbFormSchema.safeParse(values);
  return (
    <EditorSheet
      title={tx('usb-internet', 'backup.title')}
      description={tx('usb-internet', 'backup.sheet')}
      onClose={onClose}
      status={failed === undefined ? undefined : <p className="text-sm text-destructive">{failed}</p>}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          {/* a new one may be saved as it opens, once something's plugged in */}
          <Button
            disabled={!errors.success || submitting || (backupOf(config) !== undefined && !settings.dirty)}
            onClick={settings.save}
          >
            {tx('usb-internet', 'backup.save')}
          </Button>
        </>
      }
    >
      <form
        className="flex flex-col gap-5 px-6 py-5"
        onSubmit={(e) => {
          e.preventDefault();
          settings.save();
        }}
      >
        <UsbPanel
          status={status}
          kind={values.usbKind}
          connect={connect}
          onUse={(kind, device) => {
            settings.form.setFieldValue('usbKind', kind);
            settings.form.setFieldValue('usbDevice', device);
          }}
        />
        {values.usbKind === '' && <p className="text-sm text-destructive">{firstError(errors.error?.issues ?? [])}</p>}
        <UsbFields
          values={values}
          formId={settings.form.formId}
          section={BACKUP}
          layout="stacked"
          set={{
            text: (key, value) => {
              settings.form.setFieldValue(key, value);
            },
            ipType: (value) => {
              settings.form.setFieldValue('ipType', value);
            },
            roaming: (value) => {
              settings.form.setFieldValue('roaming', value);
            },
          }}
        />
        {/* so Enter saves */}
        <button type="submit" hidden aria-hidden="true" tabIndex={-1} />
      </form>
    </EditorSheet>
  );
}

/** `inUse`: the saved Multi-WAN links include it, so it can't be removed yet. */
export function UsbBackupCard({ inUse, active = false }: { inUse: boolean; active?: boolean }): ReactElement | null {
  const { data } = useSuspenseQuery(usbQueries.config());
  const { state, apply } = useApply();
  const connect = useConnectModem();
  const [open, setOpen] = useState(false);
  const backup = backupOf(data);
  // no zone to put a second one in, or the main connection has the USB port: all there is to do then is remove one
  const taken = data.zone === undefined || isUsbInterface(data.network.find((s) => s['.name'] === 'wan'));
  if (!canManageBackup(data) || (taken && backup === undefined)) return null;

  const save = async (values: UsbForm): Promise<string | undefined> => {
    if (active && changesLink(values, data)) return tx('internet', 'validate.multiWan');
    const end = await apply(backupChanges(values, data));
    if (end.phase === 'failed') return end.message;
    if (isModem(values.usbKind)) connect.mutate(values.pin === '' ? {} : { pin: values.pin });
    setOpen(false);
    return undefined;
  };

  return (
    <Card>
      <CardHeading
        title={tx('usb-internet', 'backup.title')}
        status={tx('usb-internet', backup === undefined ? 'backup.none' : inUse ? 'backup.linked' : 'backup.set')}
        action={
          taken ? undefined : (
            <Button
              variant="outline"
              size="sm"
              onClick={() => {
                setOpen(true);
              }}
            >
              <UsbIcon />
              {backup === undefined ? tx('usb-internet', 'backup.add') : tx('usb-internet', 'backup.edit')}
            </Button>
          )
        }
      />
      {backup !== undefined && (
        <CardContent className="flex flex-col gap-2">
          <ApplyStatus state={state} />
          <BackupStatus kind={usbForm(backup, null).usbKind} connect={connect} />
          <div className="flex flex-wrap items-center gap-3">
            <Button
              variant="ghost"
              size="sm"
              className="text-destructive"
              disabled={inUse || state.phase === 'applying'}
              onClick={() => {
                void apply(removeChanges(data));
              }}
            >
              {tx('usb-internet', 'backup.remove')}
            </Button>
            {inUse && <p className="text-xs text-muted-foreground">{tx('usb-internet', 'backup.inUse')}</p>}
          </div>
        </CardContent>
      )}
      {open && (
        <Sheet
          config={data}
          connect={connect}
          onSave={save}
          onClose={() => {
            setOpen(false);
          }}
        />
      )}
    </Card>
  );
}

/** Read only once there's a second connection, so the card alone asks nothing. */
function BackupStatus({ kind, connect }: { kind: UsbKind; connect: ConnectModem }): ReactElement {
  const status = useLive(usbQueries.status()).data;
  return <UsbPanel status={status} kind={kind} connect={connect} />;
}
