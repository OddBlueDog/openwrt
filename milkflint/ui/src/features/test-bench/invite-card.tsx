import { tx } from '@/i18n/core';
import { CheckIcon, CopyIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { QrCode } from '@/components/qr-code';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { errorMessage } from '@/lib/utils';
import { codeText, joinUrl } from './join-link';

/** How other devices join: the QR code (a camera opens the join page), or the code typed on the router's sign-in page. */
export function InviteCard({
  token,
  code,
  codeDisabled,
  onNewCode,
}: {
  token: string;
  code: string;
  codeDisabled: boolean;
  /** the admin's: a new token and code (the old ones stop working) */
  onNewCode: (() => Promise<void>) | undefined;
}): ReactElement {
  const url = joinUrl(token);
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  // the clipboard needs a secure page (HTTPS); over plain HTTP the link is selected for copying instead
  const canCopy = window.isSecureContext && 'clipboard' in navigator;
  const renew = async (): Promise<void> => {
    if (onNewCode === undefined) return;
    setBusy(true);
    setError(undefined);
    try {
      await onNewCode();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Card>
      <CardHeading title={tx('test-bench', 'invite.title')} description={tx('test-bench', 'invite.description')} />
      <CardContent className="flex flex-col items-center gap-4">
        <QrCode text={url} label={tx('test-bench', 'invite.qr')} className="size-44 rounded-lg border sm:size-52" />
        <div className="flex flex-col items-center gap-1">
          <span className="text-xs text-muted-foreground">{tx('test-bench', 'invite.code')}</span>
          <span
            className="font-mono text-2xl font-semibold tracking-[0.2em] tabular"
            aria-label={tx('test-bench', 'inviteCard.code', { value: code.split('').join(' ') })}
          >
            {codeText(code)}
          </span>
        </div>
        {codeDisabled && (
          <Note tone="warning" icon={<TriangleAlertIcon />} className="w-full">
            {tx('test-bench', 'invite.codeDisabled')}
          </Note>
        )}
        <div className="flex w-full min-w-0 items-center gap-2">
          <input
            readOnly
            aria-label={tx('test-bench', 'invite.link')}
            value={url}
            onFocus={(e) => {
              e.target.select();
            }}
            className="h-8 min-w-0 flex-1 rounded-md border bg-muted/40 px-2 font-mono text-xs text-muted-foreground"
          />
          {canCopy && (
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => {
                void navigator.clipboard.writeText(url).then(() => {
                  setCopied(true);
                  setTimeout(() => {
                    setCopied(false);
                  }, 2000);
                });
              }}
            >
              {copied ? <CheckIcon /> : <CopyIcon />}{' '}
              {copied ? tx('test-bench', 'invite.copied') : tx('test-bench', 'invite.copy')}
            </Button>
          )}
        </div>
        {onNewCode !== undefined && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => void renew()}
            className="text-muted-foreground"
          >
            <RefreshCwIcon /> {tx('test-bench', 'invite.newCode')}
          </Button>
        )}
        {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
      </CardContent>
    </Card>
  );
}
