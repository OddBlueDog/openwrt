import { tx } from '@/i18n/core';
// USB storage: the drives plugged into the router (each mounts by itself),
// file sharing (Samba 4) and the media server (minidlna). Both services are
// off until switched on here, and reach only the main network. The switches,
// the account's name, the password and the media server's folders save
// together from the save bar; a shared folder saves from its own sheet.
import { useSuspenseQuery } from '@tanstack/react-query';
import { FolderPlusIcon, InfoIcon, PlusIcon, RefreshCwIcon, ShieldAlertIcon, Trash2Icon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { CopyButton } from '@/components/copy-button';
import { type Column, DataTable } from '@/components/data-table';
import { EditorSheet } from '@/components/editor-sheet';
import { FormField, FormSaveBar, SegmentedField, SwitchField, TextField } from '@/components/form';
import { PageHeader } from '@/components/layout/page-header';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { GoLink } from '@/components/page-kit';
import { PageBoundary } from '@/components/page-boundary';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { ConfirmDialog } from '../firewall/parts';
import type { StorageData, StorageStatus } from './api';
import { Drives } from './drives';
import { FolderPicker } from './folder-picker';
import {
  connectLines,
  deleteShareChanges,
  type Drive,
  folderLabel,
  mediaPath,
  mountedDrives,
  needsPassword,
  type Share,
  shareState,
  storageFormSchema,
  toChanges,
  toForm,
} from './model';
import { storageQueries, useRescanMedia, useSetSharePassword } from './queries';
import { ShareSheet } from './share-sheet';

export function StoragePage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('storage', 'page.uSBStorage')}
        description={tx('storage', 'page.drivesPluggedIntoTheRouterSharedWith')}
      />
      <PageBoundary>
        <StorageBody />
      </PageBoundary>
    </>
  );
}

function StorageBody(): ReactElement {
  const { data } = useSuspenseQuery(storageQueries.settings());
  const status = useLive(storageQueries.status());
  if (data === null) {
    return (
      <Alert variant="warning">
        <ShieldAlertIcon />
        <AlertTitle>{tx('storage', 'page.notInThisFirmware')}</AlertTitle>
        <AlertDescription>{tx('storage', 'page.sambaAndMinidlnaArentInstalledSoThe')}</AlertDescription>
      </Alert>
    );
  }
  return (
    <div className="flex flex-col gap-4">
      <Drives drives={status.data?.drives} loading={status.loading} />
      <StorageSettings data={data} status={status.data} />
    </div>
  );
}

const running = (s: { on: boolean; running: boolean } | undefined): ReactElement | undefined =>
  s === undefined ? undefined : s.running ? (
    <Badge variant="success">{tx('storage', 'page.running')}</Badge>
  ) : s.on ? (
    <Badge variant="warning">{tx('storage', 'page.starting')}</Badge>
  ) : (
    <Badge variant="secondary">{tx('storage', 'page.off')}</Badge>
  );

/** The sheet: a share's section, or a new share. */
type Open = { share: Share } | { share: undefined };

function StorageSettings({ data, status }: { data: StorageData; status: StorageStatus | undefined }): ReactElement {
  const id = useId();
  const { settings: saved, config } = data;
  const drives = useMemo(() => status?.drives ?? [], [status]);
  const { state, apply, reset } = useApply();
  const [passwordStatus, setPasswordStatus] = useState<ApplyState>({ phase: 'idle' });
  const setPassword = useSetSharePassword();
  // undefined until the router says (and while it doesn't answer): sharing can't go on then
  const passwordSet = status?.account.password_set;
  const schema = useMemo(
    () => storageFormSchema({ passwordSet, savedAccount: saved.account, savedSharing: saved.sharing }),
    [passwordSet, saved.account, saved.sharing],
  );
  const savedForm = useMemo(() => toForm(saved), [saved]);
  const settings = useSettingsForm({
    schema,
    saved: savedForm,
    onSave: async (f): Promise<ApplyState> => {
      const changes = toChanges(f, saved, config, drives);
      if (f.password !== '') {
        // The password goes straight to Samba and is never staged in UCI.
        reset();
        setPasswordStatus({ phase: 'applying' });
        try {
          await setPassword.mutateAsync({ password: f.password, account: f.account });
        } catch (err) {
          const failure: ApplyState = {
            phase: 'failed',
            message: tx('storage', 'page.couldntSetThePassword', { value: errorMessage(err) }),
          };
          setPasswordStatus(failure);
          return failure;
        } finally {
          setPassword.reset();
        }
        if (changes.length === 0) {
          setPasswordStatus({ phase: 'done', nothingChanged: false });
          // No new settings will arrive to reset the form. Clear the password now.
          return { phase: 'done', nothingChanged: true };
        }
      }
      return apply(changes);
    },
  });
  const { form } = settings;
  const f = useFormValues(form);
  const [open, setOpen] = useState<Open>();
  const [deleting, setDeleting] = useState<Share>();
  const [adding, setAdding] = useState(false);
  const applying = settings.saving || state.phase === 'applying';
  const asking = needsPassword(f, { passwordSet, savedAccount: saved.account });

  const submit = async (changes: Change[]): Promise<string | undefined> => {
    const end = await apply(changes);
    if (end.phase === 'failed') return end.message;
    setOpen(undefined);
    return undefined;
  };

  const shareColumns = useMemo(
    (): Column<Share>[] => [
      { label: tx('storage', 'page.name'), cell: (s) => <span className="font-medium">{s.name}</span>, sort: (s) => s.name },
      {
        label: tx('storage', 'page.folder'),
        cell: (s) =>
          shareState(s, drives) === 'connected' ? (
            folderLabel(s.path, drives)
          ) : (
            <span className="flex flex-col">
              <span className="font-mono text-xs break-all">{s.path}</span>
              <Badge variant="outline">{tx('storage', 'page.driveNotConnected')}</Badge>
            </span>
          ),
        sort: (s) => folderLabel(s.path, drives),
      },
      {
        label: tx('storage', 'page.who'),
        cell: (s) => (s.who === 'anyone' ? tx('storage', 'page.anyoneOnMyNetwork') : tx('storage', 'page.password')),
        sort: (s) => s.who,
      },
      {
        label: tx('storage', 'page.canChangeFiles'),
        cell: (s) => (s.write ? tx('storage', 'page.yes') : tx('storage', 'page.noReadOnly')),
        sort: (s) => (s.write ? 1 : 0),
      },
    ],
    [drives],
  );

  const first = saved.shares[0]?.name ?? tx('storage', 'page.name');
  const addresses = status?.addresses ?? { ipv4: null, hostname: 'router' };

  return (
    <>
      <ApplyStatus state={state.phase === 'idle' ? passwordStatus : state} />
      <Card>
        <CardHeading
          title={tx('storage', 'page.fileSharing')}
          description={tx('storage', 'page.openTheDrivesFromWindowsMacLinux')}
          status={saved.sharing ? running(status?.sharing) : undefined}
        />
        <CardContent className="flex flex-col">
          <div className="divide-y border-t">
            <form.Field name="sharing">
              {(field) => (
                <SwitchField
                  field={field}
                  id="storage-sharing"
                  label={tx('storage', 'page.shareTheDrives')}
                  hint={tx('storage', 'page.onlyDevicesOnYourMainNetworkNever')}
                  why={<>{tx('storage', 'page.samba4SMB2AndNewerNoSMB1')}</>}
                />
              )}
            </form.Field>
            {f.sharing && asking && (
              <form.Field name="password">
                {(field) => (
                  <TextField
                    field={field}
                    id="storage-password"
                    label={tx('storage', 'page.password')}
                    type="password"
                    autoComplete="new-password"
                    hint={tx('storage', 'page.forTheSharingAccountComputersAskFor', { account: f.account })}
                  />
                )}
              </form.Field>
            )}
          </div>
          {f.sharing && (
            <MoreSettings
              summary={f.account === 'share' ? undefined : tx('storage', 'page.account', { account: f.account })}
              forceOpen={f.account !== saved.account}
            >
              <form.Field name="account">
                {(field) => (
                  <TextField
                    field={field}
                    id="storage-account"
                    label={tx('storage', 'page.accountName')}
                    trim
                    className="font-mono"
                    hint={tx('storage', 'page.theUserNameComputersAskForWith')}
                  />
                )}
              </form.Field>
              {!asking && (
                <form.Field name="password">
                  {(field) => (
                    <TextField
                      field={field}
                      id="storage-new-password"
                      label={tx('storage', 'page.newPassword')}
                      type="password"
                      autoComplete="new-password"
                      hint={tx('storage', 'page.emptyKeepsTheOneSet')}
                    />
                  )}
                </form.Field>
              )}
            </MoreSettings>
          )}
        </CardContent>
      </Card>

      {f.sharing && (
        <Card className="pb-0">
          <CardHeading
            title={tx('storage', 'page.sharedFolders')}
            description={
              saved.sharing
                ? tx('storage', 'page.aDriveAsAWholeOrA')
                : saved.shares.length === 0
                  ? tx('storage', 'page.savingWithSharingOnSharesEachDrive')
                  : tx('storage', 'page.aDriveAsAWholeOrA2')
            }
            action={
              <Button
                size="sm"
                disabled={applying || mountedDrives(drives).length === 0}
                onClick={() => {
                  setOpen({ share: undefined });
                }}
              >
                <PlusIcon /> {tx('storage', 'page.shareAFolder')}
              </Button>
            }
          />
          <DataTable
            label={tx('storage', 'page.sharedFolders')}
            columns={shareColumns}
            rows={saved.shares}
            rowKey={(s) => s.section}
            empty={
              <p className="mx-auto max-w-md py-6 text-center text-sm text-muted-foreground">
                {mountedDrives(drives).length === 0
                  ? tx('storage', 'page.plugAUSBDriveInToShare')
                  : tx('storage', 'page.nothingSharedYet')}
              </p>
            }
            framed={false}
            inset
            wide="md"
            rowProps={(s) => ({
              className: 'cursor-pointer',
              onClick: () => {
                setOpen({ share: s });
              },
            })}
          />
          {saved.sharing && saved.shares.length > 0 && (
            <div className="flex flex-col gap-2 border-t px-5 py-4 text-sm">
              <h3 className="font-medium">{tx('storage', 'page.howToConnect')}</h3>
              <ul className="flex flex-col gap-1.5">
                {connectLines(first, addresses)
                  .filter((l) => l.system !== 'Linux')
                  .map((l) => (
                    <li key={l.system} className="flex flex-wrap items-center gap-x-2">
                      <span className="w-40 text-muted-foreground">
                        {l.system === 'Windows'
                          ? tx('storage', 'page.windowsFileExplorer')
                          : tx('storage', 'page.macFinderGoConnectToServer')}
                      </span>
                      <span className="font-mono text-xs">{l.text}</span>
                      <CopyButton value={l.text} label={tx('storage', 'page.copyTheAddress', { system: l.system })} />
                    </li>
                  ))}
              </ul>
              <p className="text-xs text-muted-foreground">{tx('storage', 'page.eachSharedFolderByItsOwnName')}</p>
            </div>
          )}
        </Card>
      )}

      <Card>
        <CardHeading
          title={tx('storage', 'page.mediaServer')}
          description={tx('storage', 'page.smartTVsGamesConsolesAndVLCPlay')}
          status={saved.media ? running(status?.media) : undefined}
          action={saved.media ? <RescanButton disabled={status?.media.running !== true} /> : undefined}
        />
        <CardContent className="flex flex-col">
          <div className="divide-y border-t">
            <form.Field name="media">
              {(field) => (
                <SwitchField
                  field={field}
                  id="storage-media"
                  label={tx('storage', 'page.serveTheDrives')}
                  hint={tx('storage', 'page.tVsListItAsMainNetworkOnly', { hostname: addresses.hostname })}
                  why={<>{tx('storage', 'page.minidlnaDLNAAndUPnPAVNewFiles')}</>}
                />
              )}
            </form.Field>
            {f.media && (
              <form.Field name="mediaScope">
                {(field) => (
                  <SegmentedField
                    field={field}
                    id="storage-media-scope"
                    label={tx('storage', 'page.whatItServes')}
                    options={[
                      { value: 'all', label: tx('storage', 'page.allDrives') },
                      { value: 'chosen', label: tx('storage', 'page.chosenFolders') },
                    ]}
                  />
                )}
              </form.Field>
            )}
            {f.media && f.mediaScope === 'chosen' && (
              <form.Field name="mediaDirs" mode="array">
                {(field) => (
                  <FormField
                    field={field}
                    id={`${id}-dirs`}
                    label={tx('storage', 'page.folders')}
                    hint={tx('storage', 'page.eachOneWithAllTheFoldersIn')}
                  >
                    {() => (
                      <div className="flex flex-col gap-2">
                        <ul className="flex flex-col gap-1">
                          {field.state.value.map((d, i) => (
                            <li key={d} className="flex items-center justify-between gap-2 text-sm">
                              <span className="min-w-0 truncate">{folderLabel(mediaPath(d), drives)}</span>
                              <Button
                                variant="ghost"
                                size="sm"
                                aria-label={tx('storage', 'page.stopServing', { value: folderLabel(mediaPath(d), drives) })}
                                onClick={() => {
                                  field.removeValue(i);
                                }}
                              >
                                <Trash2Icon />
                              </Button>
                            </li>
                          ))}
                        </ul>
                        <Button
                          variant="outline"
                          size="sm"
                          className="w-fit"
                          disabled={mountedDrives(drives).length === 0}
                          onClick={() => {
                            setAdding(true);
                          }}
                        >
                          <FolderPlusIcon /> {tx('storage', 'page.addAFolder')}
                        </Button>
                        {adding && (
                          <MediaFolderSheet
                            drives={drives}
                            taken={field.state.value.map(mediaPath)}
                            onClose={() => {
                              setAdding(false);
                            }}
                            onAdd={(path) => {
                              field.pushValue(path);
                              setAdding(false);
                            }}
                          />
                        )}
                      </div>
                    )}
                  </FormField>
                )}
              </form.Field>
            )}
          </div>
          <Note tone="info" icon={<InfoIcon />} className="pt-3">
            {tx('storage', 'page.bothAreForYourMainNetworkOnly')}{' '}
            <GoLink to={pageLink('remote-access')} className="inline-flex">
              {tx('storage', 'page.remoteAccess')}
            </GoLink>
          </Note>
        </CardContent>
      </Card>

      {open !== undefined && (
        <ShareSheet
          key={open.share?.section ?? 'new'}
          share={open.share}
          shares={saved.shares}
          drives={drives}
          account={saved.account}
          samba4={config.samba4}
          applying={applying}
          onClose={() => {
            setOpen(undefined);
          }}
          onSubmit={submit}
          onDelete={() => {
            setDeleting(open.share);
          }}
        />
      )}
      {deleting !== undefined && (
        <ConfirmDialog
          title={tx('storage', 'page.stopSharing', { name: deleting.name })}
          action={tx('storage', 'shareSheet.stopSharing')}
          onClose={() => {
            setDeleting(undefined);
          }}
          onConfirm={() => {
            setDeleting(undefined);
            setOpen(undefined);
            void apply(deleteShareChanges(deleting));
          }}
        >
          <p>{tx('storage', 'page.theFilesStayOnTheDriveOnly')}</p>
        </ConfirmDialog>
      )}
      <FormSaveBar settings={settings} busy={applying || setPassword.isPending} />
    </>
  );
}

function RescanButton({ disabled }: { disabled: boolean }): ReactElement {
  const rescan = useRescanMedia();
  return (
    <span className="flex items-center gap-2">
      {rescan.error !== null && <span className="text-xs text-destructive">{rescan.error.message}</span>}
      {rescan.isSuccess && <span className="text-xs text-muted-foreground">{tx('storage', 'page.readingTheFoldersAgain')}</span>}
      <Button
        variant="outline"
        size="sm"
        disabled={disabled || rescan.isPending}
        onClick={() => {
          rescan.mutate();
        }}
      >
        <RefreshCwIcon /> {tx('storage', 'page.rescan')}
      </Button>
    </span>
  );
}

/** Picks a folder for the media server, in a sheet of its own. */
function MediaFolderSheet({
  drives,
  taken,
  onClose,
  onAdd,
}: {
  drives: readonly Drive[];
  taken: readonly string[];
  onClose: () => void;
  onAdd: (path: string) => void;
}): ReactElement {
  const id = useId();
  const [path, setPath] = useState(mountedDrives(drives)[0]?.mount ?? '');
  const already = taken.includes(path);
  return (
    <EditorSheet
      title={tx('storage', 'page.addAFolder')}
      description={tx('storage', 'page.theMediaServerServesItWithEvery')}
      onClose={onClose}
      status={already ? <p className="text-xs text-muted-foreground">{tx('storage', 'page.itsInTheListAlready')}</p> : undefined}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button
            disabled={path === '' || already}
            onClick={() => {
              onAdd(path);
            }}
          >
            {tx('storage', 'page.addIt')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2 px-6 py-5">
        <label htmlFor={id} className="text-sm font-medium">
          {tx('storage', 'page.folder')}
        </label>
        <FolderPicker id={id} drives={drives} value={path} onChange={setPath} />
      </div>
    </EditorSheet>
  );
}
