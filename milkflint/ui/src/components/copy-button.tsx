import { CheckIcon, CopyIcon } from 'lucide-react';
import { type ReactElement, useEffect, useRef, useState } from 'react';
import { cn } from '@/lib/utils';

/** Copies `text` via the Clipboard API on HTTPS/localhost, or a hidden textarea fallback on plain HTTP. */
function copyText(text: string, host: HTMLElement = document.body): boolean {
  if (window.isSecureContext && 'clipboard' in navigator) {
    void navigator.clipboard.writeText(text).catch(() => undefined);
    return true;
  }
  const active = document.activeElement;
  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.readOnly = true;
  textarea.style.cssText = 'position:fixed;top:0;left:0;opacity:0;pointer-events:none';
  host.append(textarea);
  textarea.focus({ preventScroll: true });
  textarea.setSelectionRange(0, text.length);
  // eslint-disable-next-line @typescript-eslint/no-deprecated -- the one way to copy on a plain-http page
  const ok = document.execCommand('copy');
  textarea.remove();
  if (active instanceof HTMLElement) active.focus({ preventScroll: true });
  return ok;
}

const sizes = {
  xs: { button: 'size-4 rounded-[4px]', icon: 'size-3' },
  sm: { button: 'size-6 rounded-md', icon: 'size-3.5' },
} as const;

const tones = {
  default: {
    idle: 'text-muted-foreground/60 hover:bg-muted/80 hover:text-foreground',
    copied: 'text-success',
  },
  inverted: {
    idle: 'text-background/60 hover:bg-background/15 hover:text-background',
    copied: 'text-background',
  },
} as const;

/** Compact inline copy trigger for IP, MAC, and subnet values without inflating line height. */
export function CopyButton({
  value,
  label,
  size = 'xs',
  tone = 'default',
  className,
}: {
  value: string;
  label: string;
  size?: keyof typeof sizes;
  tone?: keyof typeof tones;
  className?: string;
}): ReactElement {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | undefined>(undefined);

  useEffect(
    () => () => {
      if (timerRef.current !== undefined) window.clearTimeout(timerRef.current);
    },
    [],
  );

  const s = sizes[size];
  const t = tones[tone];
  const Icon = copied ? CheckIcon : CopyIcon;

  return (
    <button
      type="button"
      aria-label={copied ? `Copied ${label}` : `Copy ${label}`}
      title={copied ? 'Copied' : `Copy ${label}`}
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        if (!copyText(value, e.currentTarget.parentElement ?? document.body)) return;
        setCopied(true);
        if (timerRef.current !== undefined) window.clearTimeout(timerRef.current);
        timerRef.current = window.setTimeout(() => {
          setCopied(false);
        }, 1500);
      }}
      className={cn(
        'inline-flex shrink-0 cursor-pointer items-center justify-center transition-colors duration-fast focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
        s.button,
        copied ? t.copied : t.idle,
        className,
      )}
    >
      <Icon className={s.icon} aria-hidden="true" />
    </button>
  );
}
