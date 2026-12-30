// The Operating mode page's pieces: the two modes with their diagram (the
// internet, the routers and your devices, MilkFlint marked where it sits),
// the lists of what a switch changes, and the bridge fast path's switch.
import type { LucideIcon } from 'lucide-react';
import { ArrowRightIcon, GlobeIcon, LaptopIcon, RadioTowerIcon, RouterIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Field } from '@/components/field';
import { Logo } from '@/components/layout/sidebar';
import { Badge } from '@/components/ui/badge';
import { Switch } from '@/components/ui/switch';
import type { RouterMode } from '@/lib/router-mode';
import { cn } from '@/lib/utils';
import { type ChoiceOption, ChoiceCards } from '@/components/page-kit';
import { explain } from '@/components/explain';
import { tx, useT } from '@/i18n';

interface Step {
  id: string;
  icon?: LucideIcon;
  label: string;
  self?: boolean;
}

/** Internet → … → your devices, with MilkFlint where it sits in this mode. */
function Path({ steps }: { steps: readonly Step[] }): ReactElement {
  return (
    <span className="flex flex-wrap items-center gap-1.5" aria-hidden="true">
      {steps.map((s, i) => (
        <span key={s.id} className="flex items-center gap-1.5">
          {i > 0 && <ArrowRightIcon className="size-3.5 text-muted-foreground" />}
          <span
            className={cn(
              'flex items-center gap-1.5 rounded-md border bg-background px-2 py-1 text-xs whitespace-nowrap',
              s.self === true ? 'border-primary/40 bg-primary/5 font-medium text-foreground' : 'text-muted-foreground',
            )}
          >
            {s.icon !== undefined ? <s.icon className="size-3.5" /> : <Logo className="size-3.5" />}
            {s.label}
          </span>
        </span>
      ))}
    </span>
  );
}

const modes = (): readonly { mode: RouterMode; icon: LucideIcon; title: string; text: string; path: readonly Step[] }[] => [
  {
    mode: 'router',
    icon: RouterIcon,
    title: tx('mode', 'choice.router.title'),
    text: tx('mode', 'choice.router.text'),
    path: [
      { id: 'internet', icon: GlobeIcon, label: tx('mode', 'choice.path.internet') },
      { id: 'self', label: 'MilkFlint', self: true },
      { id: 'devices', icon: LaptopIcon, label: tx('mode', 'choice.path.devices') },
    ],
  },
  {
    mode: 'ap',
    icon: RadioTowerIcon,
    title: tx('mode', 'choice.ap.title'),
    text: tx('mode', 'choice.ap.text'),
    path: [
      { id: 'internet', icon: GlobeIcon, label: tx('mode', 'choice.path.internet') },
      { id: 'main', icon: RouterIcon, label: tx('mode', 'choice.path.mainRouter') },
      { id: 'self', label: 'MilkFlint', self: true },
      { id: 'devices', icon: LaptopIcon, label: tx('mode', 'choice.path.devices') },
    ],
  },
];

/** The two modes as cards to pick from, each with its diagram; nothing changes until the switch button. */
export function ModeChoice({
  value,
  current,
  disabled,
  onChange,
}: {
  value: RouterMode;
  current: RouterMode;
  disabled: boolean;
  onChange: (m: RouterMode) => void;
}): ReactElement {
  const t = useT('mode');
  const options: ChoiceOption<RouterMode>[] = modes().map((m) => ({
    value: m.mode,
    label: m.title,
    icon: m.icon,
    hint: m.text,
    badge:
      m.mode === current ? (
        <Badge variant="secondary" className="h-5 px-2 font-normal">
          {t('choice.now')}
        </Badge>
      ) : undefined,
    extra: <Path steps={m.path} />,
  }));
  return (
    <ChoiceCards
      label={t('choice.label')}
      columns={2}
      size="lg"
      value={value}
      options={options}
      disabled={disabled}
      onChange={onChange}
    />
  );
}

/** One thing a switch changes, with its icon. */
export function ChangeItem({ icon: Icon, children }: { icon: LucideIcon; children: ReactNode }): ReactElement {
  return (
    <li className="flex items-start gap-3 py-2.5 text-sm">
      <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
      <span>{children}</span>
    </li>
  );
}

/** fw4's bridge fast path (flow_offloading_bridge), as a settings row. */
export function BridgeField({
  checked,
  available,
  disabled,
  onChange,
}: {
  checked: boolean;
  available: boolean;
  disabled: boolean;
  onChange: (on: boolean) => void;
}): ReactElement {
  const t = useT('mode');
  return (
    <Field
      id="bridge-offload"
      label={t('bridge.label')}
      {...(available
        ? explain(t('bridge.explain'), ['firewall.@defaults[0].flow_offloading_bridge'])
        : { status: t('bridge.unavailable') })}
    >
      <span className="flex items-center gap-3">
        <Switch id="bridge-offload" checked={checked && available} disabled={disabled || !available} onCheckedChange={onChange} />
        <Badge variant="outline" className="font-normal">
          {t('bridge.experimental')}
        </Badge>
      </span>
    </Field>
  );
}
