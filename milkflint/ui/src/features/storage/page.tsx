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
      <PageHeader title="USB storage" description="Drives plugged into the router, shared with the computers and TVs at home." />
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
        <AlertTitle>Not in this firmware</AlertTitle>
        <AlertDescription>Samba and minidlna aren’t installed, so the router can’t share its drives.</AlertDescription>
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
    <Badge variant="success">Running</Badge>
  ) : s.on ? (
    <Badge variant="warning">Starting</Badge>
  ) : (
    <Badge variant="secondary">Off</Badge>
  );

/** The sheet: a share's section, or a new share. */
type Open = { share: Share } | { share: undefined };

function StorageSettings({ data, status }: { data: StorageData; status: StorageStatus | undefined }): ReactElement {
  const id = useId();
  const { settings: saved, config } = data;
  const drives = useMemo(() => status?.drives ?? [], [status]);
  const { state, apply } = useApply();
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
      if (f.password !== '') {
        try {
          await setPassword.mutateAsync({ password: f.password, account: f.account });
        } catch (err) {
          return { phase: 'failed', message: `Couldn’t set the password: ${errorMessage(err)}` };
        }
      }
      return apply(toChanges(f, saved, config, drives));
    },
  });
  const { form } = settings;
  const f = useFormValues(form);
  const [open, setOpen] = useState<Open>();
  const [deleting, setDeleting] = useState<Share>();
  const [adding, setAdding] = useState(false);
  const applying = state.phase === 'applying';
  const asking = needsPassword(f, { passwordSet, savedAccount: saved.account });

  const submit = async (changes: Change[]): Promise<string | undefined> => {
    const end = await apply(changes);
    if (end.phase === 'failed') return end.message;
    setOpen(undefined);
    return undefined;
  };

  const shareColumns = useMemo(
    (): Column<Share>[] => [
      { label: 'Name', cell: (s) => <span className="font-medium">{s.name}</span>, sort: (s) => s.name },
      {
        label: 'Folder',
        cell: (s) =>
          shareState(s, drives) === 'connected' ? (
            folderLabel(s.path, drives)
          ) : (
            <span className="flex flex-col">
              <span className="font-mono text-xs break-all">{s.path}</span>
              <Badge variant="outline">Drive not connected</Badge>
            </span>
          ),
        sort: (s) => folderLabel(s.path, drives),
      },
      { label: 'Who', cell: (s) => (s.who === 'anyone' ? 'Anyone on my network' : 'Password'), sort: (s) => s.who },
      { label: 'Can change files', cell: (s) => (s.write ? 'Yes' : 'No: read-only'), sort: (s) => (s.write ? 1 : 0) },
    ],
    [drives],
  );

  const first = saved.shares[0]?.name ?? 'Name';
  const addresses = status?.addresses ?? { ipv4: null, hostname: 'router' };

  return (
    <>
      <ApplyStatus state={state} />
      <Card>
        <CardHeading
          title="File sharing"
          description="Open the drives from Windows, Mac, Linux and phones’ file apps."
          status={saved.sharing ? running(status?.sharing) : undefined}
        />
        <CardContent className="flex flex-col">
          <div className="divide-y border-t">
            <form.Field name="sharing">
              {(field) => (
                <SwitchField
                  field={field}
                  id="storage-sharing"
                  label="Share the drives"
                  hint="Only devices on your main network, never the internet."
                  why={
                    <>
                      Samba 4 (SMB2 and newer; no SMB1 or NetBIOS), with Windows’ Network view through WS-Discovery. Guest Wi-Fi
                      and other subnets can’t reach it. From outside home, connect with Remote access first (with the router
                      allowed). Off, nothing runs and no port is open.
                    </>
                  }
                />
              )}
            </form.Field>
            {f.sharing && asking && (
              <form.Field name="password">
                {(field) => (
                  <TextField
                    field={field}
                    id="storage-password"
                    label="Password"
                    type="password"
                    autoComplete="new-password"
                    hint={`For the sharing account, ${f.account}: computers ask for it once.`}
                  />
                )}
              </form.Field>
            )}
          </div>
          {f.sharing && (
            <MoreSettings
              summary={f.account === 'share' ? undefined : `account ${f.account}`}
              forceOpen={f.account !== saved.account}
            >
              <form.Field name="account">
                {(field) => (
                  <TextField
                    field={field}
                    id="storage-account"
                    label="Account name"
                    trim
                    className="font-mono"
                    hint="The user name computers ask for with the password."
                  />
                )}
              </form.Field>
              {!asking && (
                <form.Field name="password">
                  {(field) => (
                    <TextField
                      field={field}
                      id="storage-new-password"
                      label="New password"
                      type="password"
                      autoComplete="new-password"
                      hint="Empty keeps the one set."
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
            title="Shared folders"
            description={
              saved.sharing
                ? 'A drive as a whole, or a folder on one. Each saves on its own.'
                : saved.shares.length === 0
                  ? 'Saving with sharing on shares each drive as a whole; change them after.'
                  : 'A drive as a whole, or a folder on one.'
            }
            action={
              <Button
                size="sm"
                disabled={applying || mountedDrives(drives).length === 0}
                onClick={() => {
                  setOpen({ share: undefined });
                }}
              >
                <PlusIcon /> Share a folder
              </Button>
            }
          />
          <DataTable
            label="Shared folders"
            columns={shareColumns}
            rows={saved.shares}
            rowKey={(s) => s.section}
            empty={
              <p className="mx-auto max-w-md py-6 text-center text-sm text-muted-foreground">
                {mountedDrives(drives).length === 0 ? 'Plug a USB drive in to share it.' : 'Nothing shared yet.'}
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
              <h3 className="font-medium">How to connect</h3>
              <ul className="flex flex-col gap-1.5">
                {connectLines(first, addresses)
                  .filter((l) => l.system !== 'Linux')
                  .map((l) => (
                    <li key={l.system} className="flex flex-wrap items-center gap-x-2">
                      <span className="w-40 text-muted-foreground">
                        {l.system === 'Windows' ? 'Windows (File Explorer)' : 'Mac (Finder → Go → Connect to Server)'}
                      </span>
                      <span className="font-mono text-xs">{l.text}</span>
                      <CopyButton value={l.text} label={`Copy the ${l.system} address`} />
                    </li>
                  ))}
              </ul>
              <p className="text-xs text-muted-foreground">
                Each shared folder by its own name. Windows’ Network view lists the router too. Linux and phones: smb:// as on a
                Mac (SMB).
              </p>
            </div>
          )}
        </Card>
      )}

      <Card>
        <CardHeading
          title="Media server"
          description="Smart TVs, games consoles and VLC play what’s on the drives."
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
                  label="Serve the drives"
                  hint={`TVs list it as ${addresses.hostname}. Main network only.`}
                  why={
                    <>
                      minidlna (DLNA and UPnP AV). New files show up by themselves; Rescan reads every folder again. Off, nothing
                      runs and no port is open.
                    </>
                  }
                />
              )}
            </form.Field>
            {f.media && (
              <form.Field name="mediaScope">
                {(field) => (
                  <SegmentedField
                    field={field}
                    id="storage-media-scope"
                    label="What it serves"
                    options={[
                      { value: 'all', label: 'All drives' },
                      { value: 'chosen', label: 'Chosen folders' },
                    ]}
                  />
                )}
              </form.Field>
            )}
            {f.media && f.mediaScope === 'chosen' && (
              <form.Field name="mediaDirs" mode="array">
                {(field) => (
                  <FormField field={field} id={`${id}-dirs`} label="Folders" hint="Each one with all the folders in it.">
                    {() => (
                      <div className="flex flex-col gap-2">
                        <ul className="flex flex-col gap-1">
                          {field.state.value.map((d, i) => (
                            <li key={d} className="flex items-center justify-between gap-2 text-sm">
                              <span className="min-w-0 truncate">{folderLabel(mediaPath(d), drives)}</span>
                              <Button
                                variant="ghost"
                                size="sm"
                                aria-label={`Stop serving ${folderLabel(mediaPath(d), drives)}`}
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
                          <FolderPlusIcon /> Add a folder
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
            Both are for your main network only. To reach them from outside home, use{' '}
            <GoLink to={pageLink('remote-access')} className="inline-flex">
              Remote access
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
          title={`Stop sharing ${deleting.name}?`}
          action="Stop sharing"
          onClose={() => {
            setDeleting(undefined);
          }}
          onConfirm={() => {
            setDeleting(undefined);
            setOpen(undefined);
            void apply(deleteShareChanges(deleting));
          }}
        >
          <p>The files stay on the drive; only the shared folder goes.</p>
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
      {rescan.isSuccess && <span className="text-xs text-muted-foreground">Reading the folders again…</span>}
      <Button
        variant="outline"
        size="sm"
        disabled={disabled || rescan.isPending}
        onClick={() => {
          rescan.mutate();
        }}
      >
        <RefreshCwIcon /> Rescan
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
      title="Add a folder"
      description="The media server serves it, with every folder in it."
      onClose={onClose}
      status={already ? <p className="text-xs text-muted-foreground">It’s in the list already.</p> : undefined}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            disabled={path === '' || already}
            onClick={() => {
              onAdd(path);
            }}
          >
            Add it
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2 px-6 py-5">
        <label htmlFor={id} className="text-sm font-medium">
          Folder
        </label>
        <FolderPicker id={id} drives={drives} value={path} onChange={setPath} />
      </div>
    </EditorSheet>
  );
}
