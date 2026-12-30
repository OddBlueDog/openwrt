import { tx } from '@/i18n/core';
import { CheckIcon, CopyIcon } from 'lucide-react';
import { type MouseEvent, type ReactElement, useEffect, useRef, useState } from 'react';
import { copyText } from '@/lib/clipboard';
import { cn } from '@/lib/utils';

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

/** Copies `value` on a click, and says so for a moment. */
function useCopy(value: string): { copied: boolean; copy: (e: MouseEvent<HTMLButtonElement>) => void } {
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<number | undefined>(undefined);

  useEffect(
    () => () => {
      if (timerRef.current !== undefined) window.clearTimeout(timerRef.current);
    },
    [],
  );

  return {
    copied,
    copy: (e) => {
      e.preventDefault();
      e.stopPropagation();
      if (!copyText(value, e.currentTarget.parentElement ?? document.body)) return;
      setCopied(true);
      if (timerRef.current !== undefined) window.clearTimeout(timerRef.current);
      timerRef.current = window.setTimeout(() => {
        setCopied(false);
      }, 1500);
    },
  };
}

/** An address that copies itself: all of it is the button, tall enough for a finger where there's no mouse. */
export function CopyValue({ value, label, className }: { value: string; label: string; className?: string }): ReactElement {
  const { copied, copy } = useCopy(value);
  const Icon = copied ? CheckIcon : CopyIcon;
  return (
    <button
      type="button"
      aria-label={tx('components', copied ? 'copyButton.copied' : 'copyButton.copy', { label })}
      title={copied ? tx('components', 'copyButton.copied2') : tx('components', 'copyButton.copy', { label })}
      onClick={copy}
      className={cn(
        'inline-flex min-h-7 max-w-full cursor-pointer items-center gap-1.5 rounded-md px-1.5 text-left font-mono text-xs text-muted-foreground transition-colors duration-fast hover:bg-accent hover:text-foreground pointer-coarse:min-h-11',
        className,
      )}
    >
      <span className="min-w-0 wrap-anywhere">{value}</span>
      <Icon className={cn('size-3 shrink-0', copied && 'text-success')} aria-hidden="true" />
    </button>
  );
}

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
  const { copied, copy } = useCopy(value);
  const s = sizes[size];
  const t = tones[tone];
  const Icon = copied ? CheckIcon : CopyIcon;

  return (
    <button
      type="button"
      aria-label={copied ? tx('components', 'copyButton.copied', { label }) : tx('components', 'copyButton.copy', { label })}
      title={copied ? tx('components', 'copyButton.copied2') : tx('components', 'copyButton.copy', { label })}
      onClick={copy}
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
