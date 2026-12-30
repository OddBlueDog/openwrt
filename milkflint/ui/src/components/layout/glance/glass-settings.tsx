// The glass's settings, in the title's line: how opaque it is, and its frost.
import { RotateCcwIcon } from 'lucide-react';
import { type ReactElement, useId, useLayoutEffect, useRef, useState } from 'react';
import { Switch } from '@/components/ui/switch';
import { tx, useT } from '@/i18n';
import { formatPercent } from '@/lib/format';
import { CLEAREST, glassFrost, glassOpacity, SOLID } from './opacity';

export function GlassSettings(): ReactElement {
  const t = useT('shell');
  const chosen = glassOpacity.use();
  const frosted = glassFrost.use();
  const [own, setOwn] = useState(SOLID);
  const slider = useRef<HTMLInputElement>(null);
  const name = useId();
  useLayoutEffect(() => {
    const input = slider.current;
    if (input === null) return;
    const readOwn = (): void => {
      const raw = getComputedStyle(input).getPropertyValue('--glass-own').trim();
      const parsed = Number(raw);
      setOwn(raw !== '' && Number.isFinite(parsed) && parsed > 0 ? parsed : SOLID);
    };
    readOwn();
    input.focus({ preventScroll: true });
    const observer = new MutationObserver(readOwn);
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['class', 'data-theme', 'data-darkmode', 'style'],
    });
    return () => {
      observer.disconnect();
    };
  }, []);
  const value = chosen ?? own;
  return (
    <>
      {/* where the panel is narrow, the slider and the frost have a line of their own under this one */}
      <div data-slot="glance-opacity" className="contents lg:flex lg:min-w-0 lg:flex-1 lg:items-center lg:gap-3">
        <label htmlFor={name} className="shrink-0 text-sm font-medium max-lg:grow">
          {t('glance.opacity')}
        </label>
        <input
          ref={slider}
          id={name}
          type="range"
          min={CLEAREST}
          max={SOLID}
          value={value}
          aria-valuetext={formatPercent(value / 100)}
          onChange={(e) => {
            glassOpacity.save(e.currentTarget.valueAsNumber);
          }}
          className="mf-glance-slider h-11 min-w-0 flex-1 cursor-pointer max-lg:order-1 max-lg:basis-1/2"
        />
        <output htmlFor={name} className="w-10 shrink-0 text-right text-sm font-medium tabular">
          {formatPercent(value / 100)}
        </output>
        <button
          type="button"
          // it keeps its place, so the slider keeps its length
          disabled={chosen === undefined && frosted}
          onClick={() => {
            glassOpacity.save(undefined);
            glassFrost.save(undefined);
            slider.current?.focus({ preventScroll: true });
          }}
          aria-label={tx('dashboard', 'page.reset')}
          title={tx('dashboard', 'page.reset')}
          className="-mx-2 grid size-9 shrink-0 cursor-pointer place-items-center rounded-full text-muted-foreground hover:bg-accent hover:text-foreground disabled:invisible pointer-coarse:size-11"
        >
          <RotateCcwIcon aria-hidden className="size-4" />
        </button>
      </div>
      <label
        data-slot="glance-frost"
        className="flex min-h-11 shrink-0 cursor-pointer items-center gap-2 text-sm font-medium max-lg:order-1"
      >
        {t('glance.frosted')}
        <Switch
          checked={frosted}
          onCheckedChange={(on) => {
            glassFrost.save(on ? undefined : false);
          }}
        />
      </label>
    </>
  );
}
