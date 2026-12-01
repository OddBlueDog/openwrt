// Raw output pane shared by Ping, Traceroute, DNS lookup and ARP scan.
// Shows the exact command the router ran, its elapsed time and exit status,
// stdout/stderr in monospace, and a plain-HTTP-safe Copy button.
import { CheckIcon, CopyIcon, TerminalIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useEffect, useRef, useState } from 'react';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { formatNumber } from '@/lib/format';
import type { CommandResult } from './api';

function formatDurationMs(ms: number): string {
  if (ms < 1000) return `${formatNumber(ms)} ms`;
  return `${(ms / 1000).toFixed(2)} s`;
}

/** Works on both HTTPS (Clipboard API) and plain HTTP router pages (textarea fallback). */
async function copyText(text: string, host: HTMLElement | null): Promise<boolean> {
  if (window.isSecureContext && 'clipboard' in navigator) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      return false;
    }
  }
  const active = document.activeElement;
  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.readOnly = true;
  textarea.style.cssText = 'position:fixed;top:0;left:0;opacity:0;pointer-events:none';
  (host ?? document.body).append(textarea);
  textarea.focus({ preventScroll: true });
  textarea.setSelectionRange(0, text.length);
  // eslint-disable-next-line @typescript-eslint/no-deprecated -- the one way to copy on a plain-http router page
  const ok = document.execCommand('copy');
  textarea.remove();
  if (active instanceof HTMLElement) active.focus({ preventScroll: true });
  return ok;
}

export function CommandOutput({ result, title = 'Command output' }: { result: CommandResult; title?: string }): ReactElement {
  const [copied, setCopied] = useState(false);
  const hostRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => {
      setCopied(false);
    }, 2000);
    return () => {
      window.clearTimeout(timer);
    };
  }, [copied]);

  const combined = [result.stdout.trimEnd(), result.stderr.trimEnd()].filter((s) => s !== '').join('\n');

  const copy = (): void => {
    const text = result.command !== '' ? `$ ${result.command}\n${combined}` : combined;
    void copyText(text, hostRef.current).then((ok) => {
      if (ok) setCopied(true);
    });
  };

  if (result.error !== undefined && result.command === '') {
    return (
      <Note tone="destructive" icon={<TriangleAlertIcon />} title="Couldn’t run diagnostic">
        {result.error}
      </Note>
    );
  }

  return (
    <div ref={hostRef} className="flex flex-col gap-2 border-t pt-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
            <TerminalIcon className="size-3.5" aria-hidden />
            {title}
          </span>
          {result.timed_out ? (
            <Badge variant="warning">Timed out</Badge>
          ) : result.ok ? (
            <Badge variant="success">Exit 0</Badge>
          ) : (
            <Badge variant="destructive">Exit {result.code}</Badge>
          )}
          <span className="text-xs text-muted-foreground tabular">{formatDurationMs(result.duration_ms)}</span>
        </div>
        {combined !== '' && (
          <Button type="button" variant="outline" size="sm" className="h-7 px-2.5 text-xs" onClick={copy}>
            {copied ? <CheckIcon aria-hidden /> : <CopyIcon aria-hidden />}
            {copied ? 'Copied' : 'Copy output'}
          </Button>
        )}
      </div>

      {result.command !== '' && (
        <p className="truncate font-mono text-xs text-muted-foreground" title={result.command}>
          $ {result.command}
        </p>
      )}

      {result.timed_out && (
        <Note tone="warning" icon={<TriangleAlertIcon />}>
          Stopped at the safety timeout; any output received so far is shown below.
        </Note>
      )}

      {result.stdout.trim() !== '' && (
        <pre
          aria-label={title}
          className="max-h-96 overflow-auto rounded-lg bg-muted p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground"
        >
          {result.stdout.trimEnd()}
        </pre>
      )}

      {result.stderr.trim() !== '' && (
        <pre
          aria-label="Error output"
          className="max-h-48 overflow-auto rounded-lg bg-destructive-subtle p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-destructive"
        >
          {result.stderr.trimEnd()}
        </pre>
      )}

      {result.stdout.trim() === '' && result.stderr.trim() === '' && (
        <p className="text-xs text-muted-foreground">The command produced no output.</p>
      )}
    </div>
  );
}
