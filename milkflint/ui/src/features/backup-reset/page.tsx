import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Backup & reset: save the settings to a file (restoring one is LuCI's, in a
// new tab), restart the router, or erase everything. A factory reset asks
// for "reset" typed out, and says what the router is afterwards: no
// password and Wi-Fi off, so only a cable reaches it.
import { ArrowRightIcon, DownloadIcon, LoaderCircleIcon, PowerIcon, RotateCcwIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useId, useState } from 'react';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { errorMessage } from '@/lib/utils';
import { BackupFirst } from './backup-first';
import { useRestart, useSaveBackup, useSavingBackup } from './queries';

type Busy = 'restarting' | 'resetting' | undefined;

/** What a factory reset leaves the router as. */
const RESET_WORD = 'reset';
const afterResetText = (): string => tx('backup-reset', 'page.theRouterComesBackAsNewAt');

/** One of the page's actions: what it does on the left, its button on the right (below on a phone). */
function Action({ title, children, action }: { title: string; children: ReactNode; action: ReactNode }): ReactElement {
  const id = useId();
  return (
    <section aria-labelledby={id} className="grid gap-3 px-5 py-5 md:grid-cols-[minmax(0,1fr)_auto] md:items-center md:gap-8">
      <div className="flex min-w-0 flex-col gap-1">
        <h2 id={id} className="text-base font-semibold">
          {title}
        </h2>
        <div className="max-w-prose text-sm text-muted-foreground">{children}</div>
      </div>
      <div className="flex flex-wrap gap-2 md:justify-end">{action}</div>
    </section>
  );
}

export function BackupResetPage(): ReactElement {
  const [dialog, setDialog] = useState<'restart' | 'reset'>();
  const [confirmText, setConfirmText] = useState('');
  const backupMutation = useSaveBackup();
  const saving = useSavingBackup();
  const restartMutation = useRestart();
  const error = restartMutation.error ?? backupMutation.error;
  const busy: Busy = !restartMutation.isPending
    ? undefined
    : restartMutation.variables === 'restart'
      ? 'restarting'
      : 'resetting';

  const backup = (): void => {
    restartMutation.reset();
    backupMutation.mutate();
  };

  const run = (what: 'restart' | 'reset'): void => {
    setDialog(undefined);
    backupMutation.reset();
    restartMutation.mutate(what);
  };

  return (
    <>
      <PageHeader title={tx('backup-reset', 'page.backupReset')} description={tx('backup-reset', 'description')} />
      <div className="flex flex-col gap-4">
        {busy !== undefined && (
          <Alert variant="info" role="status">
            <LoaderCircleIcon className="animate-spin" />
            <AlertTitle>
              {busy === 'restarting' ? tx('backup-reset', 'busy.restarting') : tx('backup-reset', 'busy.resetting')}
            </AlertTitle>
            <AlertDescription>
              {busy === 'restarting'
                ? tx('backup-reset', 'busy.restartingBody')
                : tx('backup-reset', 'page.plugACableInToSetIt', { AFTER_RESET: afterResetText() })}
            </AlertDescription>
          </Alert>
        )}
        {error !== null && (
          <Alert variant="destructive" role="alert">
            <TriangleAlertIcon />
            <AlertTitle>
              {restartMutation.error === null
                ? tx('backup-reset', 'error.backup')
                : restartMutation.variables === 'restart'
                  ? tx('backup-reset', 'restart.title')
                  : tx('backup-reset', 'reset.title')}
            </AlertTitle>
            <AlertDescription>{errorMessage(error)}</AlertDescription>
          </Alert>
        )}
        <Card className="gap-0 divide-y py-0">
          <Action
            title={tx('backup-reset', 'backup.title')}
            action={
              <>
                <Button variant="outline" onClick={backup} disabled={busy !== undefined || saving}>
                  <T
                    ns="backup-reset"
                    k="page.downloadBackup"
                    values={{ value: saving ? <LoaderCircleIcon className="animate-spin" /> : <DownloadIcon /> }}
                  />
                </Button>
                <Button variant="ghost" asChild>
                  <a href="/cgi-bin/luci/admin/system/flash">
                    {tx('backup-reset', 'backup.restore')} <ArrowRightIcon />
                  </a>
                </Button>
              </>
            }
          >
            <p>{tx('backup-reset', 'backup.body')}</p>
            <p className="mt-1">{tx('backup-reset', 'page.restoringOneIsDoneInLuCIOpenWrts')}</p>
          </Action>
          <Action
            title={tx('backup-reset', 'restart.title')}
            action={
              <Button
                variant="outline"
                onClick={() => {
                  setDialog('restart');
                }}
                disabled={busy !== undefined}
              >
                <PowerIcon /> {tx('backup-reset', 'restart.button')}
              </Button>
            }
          >
            {tx('backup-reset', 'restart.body')}
          </Action>
          <Action
            title={tx('backup-reset', 'reset.title')}
            action={
              <Button
                variant="destructive"
                onClick={() => {
                  setConfirmText('');
                  setDialog('reset');
                }}
                disabled={busy !== undefined}
              >
                <RotateCcwIcon /> {tx('backup-reset', 'reset.button')}
              </Button>
            }
          >
            <T ns="backup-reset" k="page.erasesEverySettingAndGoesBackTo" values={{ AFTER_RESET: afterResetText() }} />
          </Action>
        </Card>
      </div>

      <Dialog
        open={dialog !== undefined}
        onOpenChange={(open) => {
          if (!open) setDialog(undefined);
        }}
      >
        <DialogContent>
          {dialog === 'reset' ? (
            <>
              <DialogHeader>
                <DialogTitle>{tx('backup-reset', 'reset.dialog.title')}</DialogTitle>
                <DialogDescription>
                  <T
                    ns="backup-reset"
                    k="reset.dialog.description"
                    values={{
                      word: RESET_WORD,
                      typed: (text) => <span className="font-mono font-semibold text-foreground">{text}</span>,
                    }}
                  />
                </DialogDescription>
              </DialogHeader>
              <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('backup-reset', 'reset.dialog.wifiOff')}>
                {afterResetText()}
              </Note>
              <BackupFirst />
              <div className="flex flex-col gap-2">
                <Label htmlFor="confirm-reset">{tx('backup-reset', 'reset.dialog.label', { word: RESET_WORD })}</Label>
                <Input
                  id="confirm-reset"
                  autoComplete="off"
                  value={confirmText}
                  onChange={(e) => {
                    setConfirmText(e.target.value);
                  }}
                />
              </div>
              <DialogFooter>
                <Button
                  variant="ghost"
                  onClick={() => {
                    setDialog(undefined);
                  }}
                >
                  {tx('common', 'cancel')}
                </Button>
                <Button
                  variant="destructive"
                  disabled={saving || confirmText.trim().toLowerCase() !== RESET_WORD}
                  onClick={() => {
                    run('reset');
                  }}
                >
                  {tx('backup-reset', 'reset.dialog.confirm')}
                </Button>
              </DialogFooter>
            </>
          ) : (
            <>
              <DialogHeader>
                <DialogTitle>{tx('backup-reset', 'restart.dialog.title')}</DialogTitle>
                <DialogDescription>{tx('backup-reset', 'restart.dialog.description')}</DialogDescription>
              </DialogHeader>
              <DialogFooter>
                <Button
                  variant="ghost"
                  onClick={() => {
                    setDialog(undefined);
                  }}
                >
                  {tx('common', 'cancel')}
                </Button>
                <Button
                  onClick={() => {
                    run('restart');
                  }}
                >
                  {tx('backup-reset', 'restart.title')}
                </Button>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}
