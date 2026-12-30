import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The SSH keys tab: the keys that sign in as root without a password
// (/etc/dropbear/authorized_keys), added by pasting, dropping or picking a
// .pub file, removed after a confirm, each with the fingerprint your
// computer shows (ssh-add -l). Offer only curves the installed Dropbear
// advertises, and test the new key before retiring the previous one.
import { InfoIcon, KeyRoundIcon, LoaderCircleIcon, ShieldAlertIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Note } from '@/components/note';
import { GoLink } from '@/components/page-kit';
import { TextDrop } from '@/components/text-drop';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type { ApplyState } from '@/hooks/use-apply';
import { tabLink } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { useSaveAuthorizedKeys } from '../queries';
import type { SshState } from './api';
import { type KeyChoice, keySelection } from './key-guide';
import { addKeys, type Fit, keyLabel, removeKey, signsIn, type SshKey } from './keys';
import { MakeKeyCard } from './make-key';
import { canSignInWithPassword, serversOf } from './model';

const nameOf = (k: SshKey): string => (k.comment === '' ? tx('admin-password', 'keysTab.noName') : k.comment);

function KeyName({ k }: { k: SshKey }): ReactElement {
  return (
    <span className="flex min-w-0 flex-col">
      <span className={k.comment === '' ? 'text-muted-foreground' : undefined}>{nameOf(k)}</span>
      {k.options !== undefined && (
        <span className="truncate font-mono text-xs text-muted-foreground" title={k.options}>
          <T ns="admin-password" k="keysTab.only" values={{ options: k.options }} />
        </span>
      )}
    </span>
  );
}

function KeyType({ k }: { k: SshKey }): ReactElement {
  return (
    <span className="flex flex-wrap items-center gap-2">
      {keyLabel(k)}
      {k.bits !== undefined && (
        <span className="text-muted-foreground tabular">
          <T ns="admin-password" k="keysTab.bit" values={{ bits: k.bits }} />
        </span>
      )}
      {fitBadge[k.fit]}
    </span>
  );
}

// works: no word needed
const fitBadge: Readonly<Record<Fit, ReactNode>> = {
  get recommended() {
    return <Badge variant="success">{tx('admin-password', 'keysTab.recommended')}</Badge>;
  },
  works: null,
  get review() {
    return <Badge variant="info">{tx('admin-password', 'keysTab.review')}</Badge>;
  },
  get weak() {
    return <Badge variant="warning">{tx('admin-password', 'keysTab.weak')}</Badge>;
  },
  get unsupported() {
    return <Badge variant="warning">{tx('admin-password', 'keysTab.cantSignIn')}</Badge>;
  },
  get unverified() {
    return <Badge variant="warning">{tx('admin-password', 'keysTab.unverified')}</Badge>;
  },
};

function keyNote(k: SshKey): ReactElement | undefined {
  if (k.note === undefined) return undefined;
  return k.fit === 'review' ? (
    <Note tone="info" icon={<InfoIcon />}>
      {k.note}
    </Note>
  ) : (
    <Note tone="warning" icon={<TriangleAlertIcon />}>
      {k.note}
    </Note>
  );
}

const fingerprintOf = (k: SshKey): ReactElement => <span className="font-mono text-xs break-all">{k.fingerprint}</span>;

function RemoveKey({ k, onRemove }: { k: SshKey; onRemove: (k: SshKey) => void }): ReactElement {
  return (
    <Button
      variant="ghost"
      size="icon"
      className="size-8 shrink-0"
      aria-label={tx('admin-password', 'keysTab.remove', { value: nameOf(k) })}
      onClick={() => {
        onRemove(k);
      }}
    >
      <Trash2Icon />
    </Button>
  );
}

export function KeysTab({ data, onStatus }: { data: SshState; onStatus: (s: ApplyState) => void }): ReactElement {
  const saveKeys = useSaveAuthorizedKeys();
  const keys = data.parsedKeys;
  const servers = serversOf(data.sections);
  const passwords = canSignInWithPassword(servers);
  const [selected, setSelected] = useState<KeyChoice>('384');
  const selection = keySelection(data.curves, selected);
  const [input, setInput] = useState('');
  const pending = useMemo(
    () => (input.trim() === '' ? undefined : addKeys(data.keys, input, data.curves)),
    [data.keys, input, data.curves],
  );
  const error = pending?.error;
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState<SshKey>();
  const columns = useMemo(
    (): readonly Column<SshKey>[] => [
      { label: tx('admin-password', 'tab.name'), cell: (k) => <KeyName k={k} />, sort: nameOf, className: 'max-w-64' },
      { label: tx('admin-password', 'keysTab.type'), cell: (k) => <KeyType k={k} />, sort: keyLabel },
      { label: tx('admin-password', 'keysTab.fingerprint'), cell: fingerprintOf },
      {
        label: tx('admin-password', 'tab.remove2'),
        hidden: true,
        cell: (k) => <RemoveKey k={k} onRemove={setRemoving} />,
        className: 'w-10 text-right',
      },
    ],
    [setRemoving],
  );
  const usable = keys.filter(signsIn);
  // the last key that signs in, with password logins off: removing it would leave no way in
  const lastWayIn =
    removing !== undefined && !passwords && removing.fit !== 'unsupported' && !usable.some((k) => k.line !== removing.line);

  const write = async (text: string, title: string, note: string): Promise<boolean> => {
    setBusy(true);
    onStatus({ phase: 'applying' });
    try {
      // SSH's settings and keys are read again once written (the mutation's invalidation)
      await saveKeys.mutateAsync({ text, before: data.keys });
      onStatus({ phase: 'done', nothingChanged: false, title, note });
      return true;
    } catch (err) {
      onStatus({ phase: 'failed', message: errorMessage(err) });
      return false;
    } finally {
      setBusy(false);
    }
  };

  const add = async (): Promise<void> => {
    const r = pending;
    if (r === undefined || r.error !== undefined || r.added === 0) return;
    const one = r.added === 1;
    const note = r.notes.length > 0 ? r.notes.join(' ') : tx('admin-password', 'keysTab.testSignInInASecondTerminal');
    if (
      await write(
        r.text,
        one ? tx('admin-password', 'keysTab.keyAdded') : tx('admin-password', 'keysTab.keysAdded', { added: String(r.added) }),
        note,
      )
    )
      setInput('');
  };

  return (
    <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_26rem]">
      <div className="flex flex-col gap-4">
        <Card className="pb-0">
          <CardHeading
            title={tx('admin-password', 'keysTab.sSHKeysForRoot')}
            description={tx('admin-password', 'keysTab.addOnlyThePublicKeyPubKeep')}
          />
          <DataTable
            label={tx('admin-password', 'page.sSHKeys')}
            columns={columns}
            card={(k) => (
              <div className="flex flex-col gap-1.5 px-5 py-3 text-sm">
                <div className="flex items-start justify-between gap-3">
                  <KeyName k={k} />
                  <RemoveKey k={k} onRemove={setRemoving} />
                </div>
                <KeyType k={k} />
                {fingerprintOf(k)}
                {keyNote(k)}
              </div>
            )}
            rows={keys}
            rowKey={(k) => k.line}
            detail={keyNote}
            empty={
              <span className="flex items-center gap-2">
                <KeyRoundIcon className="size-4" aria-hidden="true" /> {tx('admin-password', 'keysTab.noSSHKeysListed')}
              </span>
            }
            defaultOrder={tx('admin-password', 'keys-tab.defaultOrder')}
            framed={false}
            inset
            wide="md"
          />
          <CardContent className="flex flex-col gap-2 border-t py-4">
            <TextDrop
              id="ssh-key-add"
              label={tx('admin-password', 'keysTab.aPublicKeyToAdd')}
              value={input}
              onChange={setInput}
              placeholder={selection.placeholder}
              accept=".pub,text/plain"
              fileLabel={tx('admin-password', 'keys-tab.fileLabel')}
              invalid={error !== undefined}
              describedBy={error === undefined ? 'ssh-key-advice' : 'ssh-key-add-error'}
              actions={
                <Button size="sm" disabled={(pending?.added ?? 0) === 0 || busy} onClick={() => void add()}>
                  {busy && <LoaderCircleIcon className="animate-spin" />}
                  {tx('admin-password', 'tab.addKey')}
                </Button>
              }
            />
            <div id="ssh-key-advice" aria-live="polite" className="flex flex-col gap-2 empty:hidden">
              {pending?.preview?.map((k) => (
                <div key={k.fingerprint} className="flex flex-col gap-1.5 rounded-lg border p-3 text-sm">
                  <KeyType k={k} />
                  {fingerprintOf(k)}
                  {keyNote(k)}
                </div>
              ))}
            </div>
            {error !== undefined && (
              <p id="ssh-key-add-error" role="alert" className="text-xs text-destructive">
                {error}
              </p>
            )}
          </CardContent>
        </Card>
        {usable.length > 0 && passwords && (
          <Note tone="info" icon={<ShieldAlertIcon />} title={tx('admin-password', 'keysTab.testKeySignInFirst')}>
            {tx('admin-password', 'keysTab.onceYouveSignedInWithYourKey')}{' '}
            <GoLink to={tabLink('admin-password', 'ssh', 'password')} className="inline-flex">
              {tx('admin-password', 'page.sSHSettings')}
            </GoLink>
            .
          </Note>
        )}
      </div>
      <MakeKeyCard selection={selection} onChange={setSelected} port={servers.find((s) => s.enabled)?.port} />
      <Dialog
        open={removing !== undefined}
        onOpenChange={(open) => {
          if (!open) setRemoving(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T
                ns="admin-password"
                k="tab.remove3"
                values={{ value: removing === undefined ? tx('admin-password', 'keysTab.thisKey') : nameOf(removing) }}
              />
            </DialogTitle>
            <DialogDescription>
              {lastWayIn
                ? tx('admin-password', 'keysTab.passwordLoginsAreOffAddAndTest')
                : tx('admin-password', 'keysTab.testAnotherWayToSignInBefore')}
            </DialogDescription>
          </DialogHeader>
          {removing !== undefined && <p className="font-mono text-xs break-all text-muted-foreground">{removing.fingerprint}</p>}
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setRemoving(undefined);
              }}
            >
              {tx('common', 'cancel')}
            </Button>
            <Button
              variant="destructive"
              disabled={lastWayIn || busy}
              onClick={() => {
                if (removing === undefined) return;
                void write(
                  removeKey(data.keys, removing.line),
                  tx('admin-password', 'keysTab.keyRemoved'),
                  tx('admin-password', 'keysTab.itNoLongerSignsIn'),
                ).then(() => {
                  setRemoving(undefined);
                });
              }}
            >
              {tx('admin-password', 'tab.remove2')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
