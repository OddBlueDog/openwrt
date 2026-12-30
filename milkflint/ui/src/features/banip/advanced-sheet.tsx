import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// The banIP page's Advanced sheet: every option of banIP's the page doesn't
// show elsewhere, as luci-app-banip has them, by what they're for: General
// (finding the internet connection, starting), Firewall (banIP's chains,
// what it does with a blocked packet, the flood limits), Logging (what's
// logged, counting, the log monitor), Downloads (how and where it fetches,
// your own lists' file), Email. Each says what it does and its default,
// with a reset; a save writes only what changed.
import {
  CableIcon,
  DownloadIcon,
  LoaderCircleIcon,
  type LucideIcon,
  MailIcon,
  RotateCcwIcon,
  ScrollTextIcon,
  ShieldIcon,
  UploadIcon,
} from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { type ChangeEvent, type ReactElement, type ReactNode, useId, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { Switch } from '@/components/ui/switch';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { leadingZerosError } from '@/lib/schemas';
import { cn, errorMessage } from '@/lib/utils';
import { Opt } from '../firewall/sheet-parts';
import {
  type BanipConfig,
  customFile,
  importFeeds,
  installPackage,
  type MailAccount,
  type MailSettings,
  saveMail,
  testMail,
} from './api';
import { banipQueries, useBanipWrite } from './queries';
import {
  checkValue,
  effective,
  type OptionName,
  type Options,
  OPTIONS,
  type OptionSpec,
  optionChanges,
  type OptionValue,
} from './options';

const LOG_OPTION = 'ban_logterm';

type TabId = 'general' | 'firewall' | 'logging' | 'downloads' | 'email';
const TABS: { id: TabId; label: string; icon: LucideIcon }[] = [
  {
    id: 'general',
    get label(): string {
      return tx('banip', 'advanced.tab.general');
    },
    icon: CableIcon,
  },
  {
    id: 'firewall',
    get label(): string {
      return tx('banip', 'advanced.tab.firewall');
    },
    icon: ShieldIcon,
  },
  {
    id: 'logging',
    get label(): string {
      return tx('banip', 'advanced.tab.logging');
    },
    icon: ScrollTextIcon,
  },
  {
    id: 'downloads',
    get label(): string {
      return tx('banip', 'advanced.tab.downloads');
    },
    icon: DownloadIcon,
  },
  {
    id: 'email',
    get label(): string {
      return tx('banip', 'advanced.tab.email');
    },
    icon: MailIcon,
  },
];

interface Def {
  name: OptionName;
  label: string;
  hint: string;
  choices?: readonly { value: string; label: string }[];
  unit?: string;
  /** shown only when this holds */
  when?: (o: Options) => boolean;
  /** what banIP runs with now, from its runtime information */
  now?: (c: BanipConfig) => string | undefined;
  placeholder?: string;
}

const autoOff = (o: Options): boolean => effective(o, 'ban_autodetect') === '0';
const nft = (k: string) => (c: BanipConfig) => c.runtime?.nft[k] ?? undefined;

const FIELDS: Record<TabId, readonly { title: string; fields: readonly Def[]; logTerms?: true }[]> = {
  general: [
    {
      get title(): string {
        return tx('banip', 'advanced.group.internet');
      },
      fields: [
        {
          name: 'ban_autodetect',
          get label(): string {
            return tx('banip', 'advanced.autodetect.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.autodetect.hint');
          },
        },
        {
          name: 'ban_protov4',
          label: 'IPv4',
          get hint(): string {
            return tx('banip', 'advanced.protov4.hint');
          },
          when: autoOff,
        },
        {
          name: 'ban_protov6',
          label: 'IPv6',
          get hint(): string {
            return tx('banip', 'advanced.protov6.hint');
          },
          when: autoOff,
        },
        {
          name: 'ban_ifv4',
          get label(): string {
            return tx('banip', 'advanced.ifv4.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.ifv4.hint');
          },
          when: autoOff,
          now: (c) => c.runtime?.interfaces.join(' '),
        },
        {
          name: 'ban_ifv6',
          get label(): string {
            return tx('banip', 'advanced.ifv6.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.ifv6.hint');
          },
          when: autoOff,
        },
        {
          name: 'ban_dev',
          get label(): string {
            return tx('banip', 'advanced.dev.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.dev.hint');
          },
          when: autoOff,
          now: (c) => c.runtime?.devices.join(' '),
        },
      ],
    },
    {
      get title(): string {
        return tx('banip', 'advanced.group.starting');
      },
      fields: [
        {
          name: 'ban_trigger',
          get label(): string {
            return tx('banip', 'advanced.trigger.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.trigger.hint');
          },
          now: (c) => c.runtime?.triggers.join(' '),
        },
        {
          name: 'ban_triggerdelay',
          get label(): string {
            return tx('banip', 'advanced.triggerdelay.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.triggerdelay.hint');
          },
          unit: 's',
        },
      ],
    },
  ],
  firewall: [
    {
      get title(): string {
        return tx('banip', 'advanced.group.blocked');
      },
      fields: [
        {
          name: 'ban_blockpolicy',
          get label(): string {
            return tx('banip', 'activity.report.column.in');
          },
          get hint(): string {
            return tx('banip', 'advanced.blockpolicy.hint');
          },
          choices: [
            {
              value: 'drop',
              get label(): string {
                return tx('banip', 'advanced.blockpolicy.drop');
              },
            },
            {
              value: 'reject',
              get label(): string {
                return tx('banip', 'advanced.blockpolicy.reject');
              },
            },
          ],
        },
        {
          name: 'ban_nftpriority',
          get label(): string {
            return tx('banip', 'advanced.nftpriority.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.nftpriority.hint');
          },
          now: nft('priority'),
        },
        {
          name: 'ban_allowflag',
          get label(): string {
            return tx('banip', 'advanced.allowflag.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.allowflag.hint');
          },
          placeholder: 'tcp udp 443',
        },
        {
          name: 'ban_vlanallow',
          get label(): string {
            return tx('banip', 'advanced.vlanallow.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.vlanallow.hint');
          },
        },
        {
          name: 'ban_vlanblock',
          get label(): string {
            return tx('banip', 'advanced.vlanblock.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.vlanblock.hint');
          },
        },
        {
          name: 'ban_bcp38',
          get label(): string {
            return tx('banip', 'advanced.bcp38.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.bcp38.hint');
          },
        },
      ],
    },
    {
      get title(): string {
        return tx('banip', 'advanced.group.floods');
      },
      fields: [
        {
          name: 'ban_icmplimit',
          label: 'ICMP',
          get hint(): string {
            return tx('banip', 'advanced.icmplimit.hint');
          },
          unit: '/s',
        },
        {
          name: 'ban_synlimit',
          get label(): string {
            return tx('banip', 'advanced.synlimit.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.synlimit.hint');
          },
          unit: '/s',
        },
        {
          name: 'ban_udplimit',
          get label(): string {
            return tx('banip', 'advanced.udplimit.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.udplimit.hint');
          },
          unit: '/s',
        },
      ],
    },
    {
      get title(): string {
        return tx('banip', 'advanced.group.sets');
      },
      fields: [
        {
          name: 'ban_nftpolicy',
          get label(): string {
            return tx('banip', 'advanced.nftpolicy.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.nftpolicy.hint');
          },
          choices: [
            {
              value: 'memory',
              get label(): string {
                return tx('banip', 'advanced.nftpolicy.memory');
              },
            },
            {
              value: 'performance',
              get label(): string {
                return tx('banip', 'advanced.nftpolicy.performance');
              },
            },
          ],
          now: nft('policy'),
        },
        {
          name: 'ban_splitsize',
          get label(): string {
            return tx('banip', 'advanced.splitsize.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.splitsize.hint');
          },
          get unit(): string {
            return tx('banip', 'advanced.splitsize.unit');
          },
        },
        {
          name: 'ban_nftretry',
          get label(): string {
            return tx('banip', 'advanced.nftretry.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.nftretry.hint');
          },
        },
        {
          name: 'ban_cores',
          get label(): string {
            return tx('banip', 'advanced.cores.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.cores.hint');
          },
        },
      ],
    },
  ],
  logging: [
    {
      get title(): string {
        return tx('banip', 'advanced.group.counting');
      },
      fields: [
        {
          name: 'ban_nftcount',
          get label(): string {
            return tx('banip', 'advanced.nftcount.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.nftcount.hint');
          },
        },
        {
          name: 'ban_logprerouting',
          get label(): string {
            return tx('banip', 'advanced.logprerouting.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.logprerouting.hint');
          },
        },
        {
          name: 'ban_nftloglevel',
          get label(): string {
            return tx('banip', 'advanced.nftloglevel.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.nftloglevel.hint');
          },
          choices: ['emerg', 'alert', 'crit', 'err', 'warn', 'notice', 'info', 'debug'].map((v) => ({ value: v, label: v })),
        },
        {
          name: 'ban_logratelimit',
          get label(): string {
            return tx('banip', 'advanced.logratelimit.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.logratelimit.hint');
          },
        },
        {
          name: 'ban_logburstlimit',
          get label(): string {
            return tx('banip', 'advanced.logburstlimit.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.logburstlimit.hint');
          },
        },
        {
          name: 'ban_debug',
          get label(): string {
            return tx('banip', 'advanced.debug.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.debug.hint');
          },
        },
      ],
    },
    {
      get title(): string {
        return tx('banip', 'advanced.group.monitor');
      },
      logTerms: true,
      fields: [
        {
          name: 'ban_loglimit',
          get label(): string {
            return tx('banip', 'advanced.loglimit.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.loglimit.hint');
          },
        },
        {
          name: 'ban_logcount',
          get label(): string {
            return tx('banip', 'advanced.logcount.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.logcount.hint');
          },
        },
        {
          name: 'ban_nftexpiry',
          get label(): string {
            return tx('banip', 'advanced.nftexpiry.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.nftexpiry.hint');
          },
          get placeholder(): string {
            return tx('banip', 'advanced.nftexpiry.placeholder');
          },
        },
        {
          name: 'ban_autoblocklist',
          get label(): string {
            return tx('banip', 'advanced.autoblocklist.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.autoblocklist.hint');
          },
        },
        {
          name: 'ban_autoblocksubnet',
          get label(): string {
            return tx('banip', 'advanced.autoblocksubnet.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.autoblocksubnet.hint');
          },
        },
        {
          name: 'ban_logreadfile',
          get label(): string {
            return tx('banip', 'advanced.logreadfile.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.logreadfile.hint');
          },
          placeholder: '/var/log/messages',
        },
        {
          name: 'ban_remotelog',
          get label(): string {
            return tx('banip', 'advanced.remotelog.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.remotelog.hint');
          },
        },
        {
          name: 'ban_remotetoken',
          get label(): string {
            return tx('banip', 'advanced.remotetoken.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.remotetoken.hint');
          },
          when: (o) => effective(o, 'ban_remotelog') === '1',
        },
      ],
    },
  ],
  downloads: [
    {
      get title(): string {
        return tx('banip', 'advanced.group.fetching');
      },
      fields: [
        {
          name: 'ban_fetchcmd',
          get label(): string {
            return tx('banip', 'advanced.fetchcmd.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.fetchcmd.hint');
          },
          choices: [
            { value: 'uclient-fetch', label: 'uclient-fetch' },
            { value: 'curl', label: 'curl' },
            { value: 'wget', label: 'wget' },
          ],
          now: (c) => c.runtime?.system.fetch ?? undefined,
        },
        {
          name: 'ban_fetchretry',
          get label(): string {
            return tx('banip', 'advanced.fetchretry.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.fetchretry.hint');
          },
        },
        {
          name: 'ban_fetchinsecure',
          get label(): string {
            return tx('banip', 'advanced.fetchinsecure.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.fetchinsecure.hint');
          },
        },
        {
          name: 'ban_resolver',
          get label(): string {
            return tx('banip', 'advanced.resolver.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.resolver.hint');
          },
          get placeholder(): string {
            return tx('banip', 'advanced.resolver.placeholder');
          },
        },
      ],
    },
    {
      get title(): string {
        return tx('banip', 'advanced.group.processing');
      },
      fields: [
        {
          name: 'ban_deduplicate',
          get label(): string {
            return tx('banip', 'advanced.deduplicate.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.deduplicate.hint');
          },
        },
        {
          name: 'ban_nicelimit',
          get label(): string {
            return tx('banip', 'advanced.nicelimit.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.nicelimit.hint');
          },
        },
        {
          name: 'ban_filelimit',
          get label(): string {
            return tx('banip', 'advanced.filelimit.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.filelimit.hint');
          },
        },
        {
          name: 'ban_basedir',
          get label(): string {
            return tx('banip', 'advanced.basedir.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.basedir.hint');
          },
        },
        {
          name: 'ban_backupdir',
          get label(): string {
            return tx('banip', 'advanced.backupdir.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.backupdir.hint');
          },
        },
        {
          name: 'ban_reportdir',
          get label(): string {
            return tx('banip', 'advanced.reportdir.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.reportdir.hint');
          },
        },
        {
          name: 'ban_errordir',
          get label(): string {
            return tx('banip', 'advanced.errordir.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.errordir.hint');
          },
        },
      ],
    },
  ],
  email: [
    {
      get title(): string {
        return tx('banip', 'advanced.group.mails');
      },
      fields: [
        {
          name: 'ban_mailnotification',
          get label(): string {
            return tx('banip', 'advanced.mailnotification.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.mailnotification.hint');
          },
        },
        {
          name: 'ban_mailreceiver',
          get label(): string {
            return tx('banip', 'advanced.mailreceiver.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.mailreceiver.hint');
          },
          placeholder: 'you@example.com',
        },
        {
          name: 'ban_mailsender',
          get label(): string {
            return tx('banip', 'advanced.mailsender.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.mailsender.hint');
          },
        },
        {
          name: 'ban_mailtopic',
          get label(): string {
            return tx('banip', 'advanced.mailtopic.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.mailtopic.hint');
          },
        },
        {
          name: 'ban_mailprofile',
          get label(): string {
            return tx('banip', 'advanced.mailprofile.label');
          },
          get hint(): string {
            return tx('banip', 'advanced.mailprofile.hint');
          },
        },
      ],
    },
  ],
};

const DEFAULT = '__default';

/** A list as words: typed freely, kept as the words it holds. */
function ListInput({
  id,
  value,
  invalid,
  onChange,
}: {
  id: string;
  value: readonly string[];
  invalid: boolean;
  onChange: (v: string[]) => void;
}): ReactElement {
  const [text, setText] = useState(value.join(' '));
  return (
    <Input
      id={id}
      value={text}
      spellCheck={false}
      className="font-mono text-xs"
      placeholder={tx('banip', 'advanced.list.none')}
      aria-invalid={invalid}
      onChange={(e) => {
        setText(e.target.value);
        onChange(e.target.value.split(/[\s,]+/).filter((w) => w !== ''));
      }}
    />
  );
}

function Row({
  def,
  o,
  saved,
  c,
  set,
  error,
}: {
  def: Def;
  o: Options;
  saved: Options;
  c: BanipConfig;
  set: (n: OptionName, v: OptionValue) => void;
  error: string | undefined;
}): ReactElement | null {
  const id = useId();
  if (def.when !== undefined && !def.when(o)) return null;
  const spec: OptionSpec = OPTIONS[def.name];
  const value = o[def.name] ?? null;
  const shown = effective(o, def.name);
  const changed = JSON.stringify(value ?? null) !== JSON.stringify(saved[def.name] ?? null);
  const now = def.now?.(c);
  const reset =
    value !== null && !(typeof value !== 'string' && value.length === 0) ? (
      <Button
        size="sm"
        variant="ghost"
        className="h-6 px-1.5 text-xs text-muted-foreground"
        onClick={() => {
          set(def.name, null);
        }}
      >
        <RotateCcwIcon className="size-3" /> {tx('banip', 'advanced.default')}
      </Button>
    ) : null;
  let control: ReactNode;
  if (spec.type === 'bool') {
    control = (
      <Switch
        id={id}
        checked={shown === '1'}
        onCheckedChange={(v) => {
          set(def.name, v ? '1' : '0');
        }}
      />
    );
  } else if (def.choices !== undefined) {
    control = (
      <Select
        value={value === null ? DEFAULT : (value as string)}
        onValueChange={(v) => {
          set(def.name, v === DEFAULT ? null : v);
        }}
      >
        <SelectTrigger id={id} className="w-full sm:w-64">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={DEFAULT}>
            <T
              ns="banip"
              k="advancedSheet.default"
              values={{
                value:
                  spec.default !== undefined
                    ? ` (${def.choices.find((x) => x.value === spec.default)?.label ?? spec.default})`
                    : '',
              }}
            />
          </SelectItem>
          {def.choices.map((x) => (
            <SelectItem key={x.value} value={x.value}>
              {x.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    );
  } else if (spec.type === 'list') {
    control = (
      <ListInput
        id={id}
        value={typeof shown === 'string' ? [] : shown}
        invalid={error !== undefined}
        onChange={(words) => {
          set(def.name, words);
        }}
      />
    );
  } else {
    control = (
      <div className="flex items-center gap-2">
        <Input
          id={id}
          value={typeof value === 'string' ? value : ''}
          placeholder={def.placeholder ?? spec.default ?? ''}
          spellCheck={false}
          inputMode={spec.type === 'int' ? 'numeric' : undefined}
          className={cn(spec.type === 'int' ? 'w-32' : 'w-full', spec.type !== 'int' && 'font-mono text-xs')}
          aria-invalid={error !== undefined}
          onChange={(e) => {
            set(def.name, e.target.value === '' ? null : e.target.value);
          }}
        />
        {def.unit !== undefined && <span className="text-xs text-muted-foreground">{def.unit}</span>}
      </div>
    );
  }
  return (
    <div className={cn('grid gap-1.5', spec.type === 'bool' && 'grid-cols-[1fr_auto] items-start gap-x-3')}>
      <div className="flex min-w-0 flex-wrap items-center gap-2 text-sm font-medium">
        <label htmlFor={id}>{def.label}</label>
        <Opt>{def.name}</Opt>
        {changed && (
          <span className="flex items-center gap-1 text-xs font-medium text-primary">
            <span className="size-1.5 rounded-full bg-primary" />
            {tx('banip', 'protection.feed.changed')}
          </span>
        )}
        {reset}
      </div>
      {spec.type === 'bool' ? <div className="row-span-2 pt-0.5">{control}</div> : control}
      {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
      <p className={cn('text-xs text-muted-foreground', spec.type === 'bool' && 'col-start-1')}>
        {def.hint}
        {now !== undefined && now !== '' && (
          <span>
            {' '}
            {tx('banip', 'advancedSheet.now')} <span className="font-mono">{now}</span>.
          </span>
        )}
      </p>
    </div>
  );
}

const ERR: Record<string, string> = {
  get range(): string {
    return tx('banip', 'advanced.error.range');
  },
  get format(): string {
    return tx('banip', 'advanced.error.format');
  },
  get value(): string {
    return tx('banip', 'advanced.error.value');
  },
  get item(): string {
    return tx('banip', 'advanced.error.item');
  },
  get feed(): string {
    return tx('banip', 'advanced.error.feed');
  },
  get duplicate(): string {
    return tx('banip', 'advanced.error.duplicate');
  },
  get regex(): string {
    return tx('banip', 'advanced.error.regex');
  },
  get path(): string {
    return tx('banip', 'advanced.error.path');
  },
  get bool(): string {
    return tx('banip', 'advanced.error.bool');
  },
};

function LogTerms({ o, set }: { o: Options; set: (n: OptionName, v: OptionValue) => void }): ReactElement {
  const terms = effective(o, LOG_OPTION) as readonly string[];
  const [t, setT] = useState('');
  const presets = [
    { value: 'Exit before auth from', label: tx('banip', 'advancedSheet.sSHDropbear') },
    { value: 'luci: failed login', label: 'LuCI' },
    { value: 'error: maximum authentication attempts exceeded', label: tx('banip', 'advancedSheet.sSHOpenSSH') },
    { value: 'sshd.*Connection closed by.*\\[preauth\\]', label: tx('banip', 'advanced.logterm.sshClosed') },
    { value: 'SecurityEvent=\\"InvalidAccountID\\".*RemoteAddress=', label: tx('banip', 'advancedSheet.asterisk') },
    { value: 'TLS Error: could not determine wrapping from \\[AF_INET\\]', label: 'OpenVPN' },
    { value: 'AdGuardHome.*\\[error\\].*/control/login: from ip', label: 'AdGuard Home' },
    { value: 'received a suspicious remote IP', label: tx('banip', 'advanced.logterm.remote') },
  ];
  const err = checkValue(LOG_OPTION, [...terms, ...(t === '' ? [] : [t])]);
  return (
    <div className="grid gap-1.5">
      <div className="flex items-center gap-2 text-sm font-medium">
        <span>{tx('banip', 'advanced.logterm.label')}</span>
        <Opt>{LOG_OPTION}</Opt>
      </div>
      <ul className="flex flex-col gap-1">
        {terms.map((x) => (
          <li key={x} className="flex items-center gap-2">
            <span className="min-w-0 flex-1 truncate font-mono text-xs">{x}</span>
            <span className="text-xs text-muted-foreground">{presets.find((p) => p.value === x)?.label}</span>
            <Button
              size="sm"
              variant="ghost"
              className="h-6 px-2 text-xs"
              onClick={() => {
                set(
                  LOG_OPTION,
                  terms.filter((y) => y !== x),
                );
              }}
            >
              {tx('banip', 'feedSheet.remove')}
            </Button>
          </li>
        ))}
      </ul>
      <div className="flex flex-wrap gap-1">
        {presets
          .filter((p) => !terms.includes(p.value))
          .map((p) => (
            <Button
              key={p.value}
              size="sm"
              variant="outline"
              className="h-7 text-xs"
              onClick={() => {
                set(LOG_OPTION, [...terms, p.value]);
              }}
            >
              + {p.label}
            </Button>
          ))}
      </div>
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (t !== '' && err === null) {
            set(LOG_OPTION, [...terms, t]);
            setT('');
          }
        }}
      >
        <Input
          aria-label={tx('banip', 'advanced.logterm.own')}
          value={t}
          placeholder={tx('banip', 'advanced.logterm.own')}
          className="font-mono text-xs"
          onChange={(e) => {
            setT(e.target.value);
          }}
        />
        <Button type="submit" variant="outline" disabled={t === '' || err !== null}>
          {tx('banip', 'protection.asns.add')}
        </Button>
      </form>
      <p className="text-xs text-muted-foreground">{tx('banip', 'advanced.logterm.hint')}</p>
    </div>
  );
}

function CustomFile({ c, onChanged }: { c: BanipConfig; onChanged: () => void }): ReactElement {
  const [busy, setBusy] = useState<string>();
  const [note, setNote] = useState<string>();
  // banIP's reads are asked again once a write went through
  const write = useBanipWrite();
  const file = useRef<HTMLInputElement>(null);
  const own = (c.catalogue ?? []).filter((f) => f.own);
  const run = (what: string, fn: () => Promise<unknown>, done: string): void => {
    setBusy(what);
    setNote(undefined);
    write.mutateAsync(fn).then(
      () => {
        setBusy(undefined);
        setNote(done);
        onChanged();
      },
      (err: unknown) => {
        setBusy(undefined);
        setNote(errorMessage(err));
      },
    );
  };
  const exportOwn = (): void => {
    const o: Record<string, unknown> = {};
    for (const f of own)
      o[f.name] = {
        url_4: f.url_4 ?? undefined,
        url_6: f.url_6 ?? undefined,
        rule: f.rule,
        chain: f.chain,
        descr: f.descr,
        flag: f.flag ?? undefined,
      };
    const url = URL.createObjectURL(new Blob([JSON.stringify(o, null, '\t')], { type: 'application/json' }));
    const a = document.createElement('a');
    a.href = url;
    a.download = 'banip.custom.feeds.json';
    a.click();
    URL.revokeObjectURL(url);
  };
  return (
    <section className="flex flex-col gap-3 border-t pt-5">
      <h3 className="text-sm font-semibold">{tx('banip', 'advanced.custom.title')}</h3>
      <p className="text-xs text-muted-foreground">
        <T
          ns="banip"
          k="advancedSheet.banIPReadsEtcBanipBanipCustomFeeds"
          values={{
            value:
              c.custom?.state === 'edited'
                ? tx('banip', 'advanced.custom.edited')
                : own.length === 0
                  ? tx('banip', 'advanced.custom.none')
                  : tx('banip', 'advancedSheet.yours', { value: own.map((f) => f.name).join(', ') }),
          }}
        />
      </p>
      <div className="flex flex-wrap gap-2">
        {c.custom?.state === 'edited' && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy !== undefined}
            onClick={() => {
              run('adopt', () => customFile('adopt'), tx('banip', 'advanced.custom.adopted'));
            }}
          >
            {busy === 'adopt' && <LoaderCircleIcon className="animate-spin" />}
            {tx('banip', 'advanced.custom.adopt')}
          </Button>
        )}
        <Button size="sm" variant="outline" disabled={own.length === 0} onClick={exportOwn}>
          <DownloadIcon /> {tx('banip', 'advanced.custom.export')}
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={busy !== undefined || c.custom?.state === 'edited'}
          onClick={() => file.current?.click()}
        >
          <UploadIcon /> {tx('banip', 'advanced.custom.import')}
        </Button>
        <input
          ref={file}
          type="file"
          accept=".json,application/json"
          className="hidden"
          onChange={(e: ChangeEvent<HTMLInputElement>) => {
            const f = e.target.files?.[0];
            if (f !== undefined)
              void f.text().then((x) => {
                run('import', () => importFeeds(x), tx('banip', 'advanced.custom.imported'));
              });
            e.target.value = '';
          }}
        />
        {(own.length > 0 || c.custom?.state === 'edited') && (
          <Button
            size="sm"
            variant="ghost"
            className="text-destructive"
            disabled={busy !== undefined}
            onClick={() => {
              run('reset', () => customFile('reset'), tx('banip', 'advanced.custom.resetDone'));
            }}
          >
            {tx('banip', 'advanced.custom.reset')}
          </Button>
        )}
      </div>
      {note !== undefined && <p className="text-xs text-muted-foreground">{note}</p>}
    </section>
  );
}

function MailAccountForm({ c, onChanged }: { c: BanipConfig; onChanged: () => void }): ReactElement {
  const [f, setF] = useState<MailSettings>({ host: '', port: 587, tls: 'starttls', user: '', password: '', from: '' });
  const [busy, setBusy] = useState<string>();
  const [note, setNote] = useState<string>();
  // banIP's reads are asked again once a write went through
  const write = useBanipWrite();
  const installed = c.tools?.msmtp === true;
  const install = c.install;
  // the account as saved (read once msmtp is there): the form starts from the first read
  const m = useQuery({ ...banipQueries.mail(), enabled: installed }).data;
  const [base, setBase] = useState<MailAccount>();
  if (m !== undefined && base === undefined) {
    setBase(m);
    setF({
      host: m.host ?? '',
      port: m.port ?? 587,
      tls: m.tls ?? 'starttls',
      user: m.user ?? '',
      password: '',
      from: m.from ?? '',
    });
  }
  const run = (what: string, fn: () => Promise<unknown>, done: string): void => {
    setBusy(what);
    setNote(undefined);
    write.mutateAsync(fn).then(
      () => {
        setBusy(undefined);
        setNote(done);
        onChanged();
      },
      (err: unknown) => {
        setBusy(undefined);
        setNote(errorMessage(err));
      },
    );
  };
  if (!installed) {
    return (
      <section className="flex flex-col gap-3 border-t pt-5">
        <h3 className="text-sm font-semibold">{tx('banip', 'advanced.mail.title')}</h3>
        <p className="text-xs text-muted-foreground">{tx('banip', 'advanced.mail.missing')}</p>
        {install?.package === 'msmtp' && install.busy ? (
          <p className="flex items-center gap-2 text-sm text-muted-foreground">
            <LoaderCircleIcon className="size-4 animate-spin" /> {tx('banip', 'advanced.mail.installing')}
          </p>
        ) : (
          <Button
            size="sm"
            variant="outline"
            className="w-fit"
            disabled={busy !== undefined}
            onClick={() => {
              run('install', () => installPackage('msmtp'), tx('banip', 'advanced.mail.installStarted'));
            }}
          >
            <DownloadIcon /> {tx('banip', 'advanced.mail.install')}
          </Button>
        )}
        {install?.package === 'msmtp' && install.ok === false && (
          <p className="text-xs text-destructive">
            <T
              ns="banip"
              k="advancedSheet.theLastInstallDidntWork"
              values={{ value: install.log?.split('\n').slice(-2).join(' ') }}
            />
          </p>
        )}
        {note !== undefined && <p className="text-xs text-muted-foreground">{note}</p>}
      </section>
    );
  }
  const bad =
    f.host === '' || !/^[A-Za-z0-9.-]+$/.test(f.host) || f.port < 1 || f.port > 65535 || !/^[^@\s]+@[^@\s]+$/.test(f.from);
  const input = (
    k: keyof MailSettings,
    label: string,
    props: Partial<{ type: string; placeholder: string; mono: boolean }> = {},
  ): ReactElement => (
    <label className="grid gap-1 text-sm">
      <span className="font-medium">{label}</span>
      <Input
        type={props.type ?? 'text'}
        value={String(f[k])}
        placeholder={props.placeholder}
        className={cn(props.mono === true && 'font-mono text-xs')}
        autoComplete={k === 'password' ? 'new-password' : 'off'}
        onChange={(e) => {
          const n = Number(e.target.value);
          setF({ ...f, [k]: k === 'port' ? (Number.isNaN(n) ? 0 : n) : e.target.value });
        }}
      />
    </label>
  );
  return (
    <section className="flex flex-col gap-3 border-t pt-5">
      <h3 className="text-sm font-semibold">{tx('banip', 'advanced.mail.title')}</h3>
      <p className="text-xs text-muted-foreground">
        {tx('banip', 'advancedSheet.theMailServerMsmtpSendsThroughAs')} {m?.profile ?? 'ban_notify'}
        {carryOn(tx('banip', 'advancedSheet.inEtcMsmtprcOnlyRootCanRead'))}
        {m?.elsewhere === true ? tx('banip', 'advancedSheet.thatFileHasAnAccountOfThis') : ''}
      </p>
      <div className="grid gap-3 sm:grid-cols-2">
        {input('host', tx('banip', 'advanced.mail.server'), { placeholder: 'smtp.example.com', mono: true })}
        {input('port', tx('banip', 'advanced.mail.port'), { type: 'number' })}
        <div className="grid gap-1 text-sm">
          <span id="banip-mail-tls" className="font-medium">
            {tx('banip', 'advanced.mail.tls')}
          </span>
          <Select
            value={f.tls}
            onValueChange={(v) => {
              setF({ ...f, tls: v as MailSettings['tls'] });
            }}
          >
            <SelectTrigger aria-labelledby="banip-mail-tls">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="starttls">{tx('banip', 'advanced.mail.tls.starttls')}</SelectItem>
              <SelectItem value="tls">{tx('banip', 'advanced.mail.tls.tls')}</SelectItem>
              <SelectItem value="off">{tx('banip', 'advanced.mail.tls.off')}</SelectItem>
            </SelectContent>
          </Select>
        </div>
        {input('from', tx('banip', 'advanced.mail.from'), { placeholder: 'router@example.com', mono: true })}
        {input('user', tx('banip', 'advanced.mail.user'))}
        {input(
          'password',
          m?.password === true ? tx('banip', 'advanced.mail.passwordKept') : tx('banip', 'advanced.mail.password'),
          { type: 'password' },
        )}
      </div>
      <div className="flex flex-wrap gap-2">
        <Button
          size="sm"
          disabled={busy !== undefined || bad}
          onClick={() => {
            run('save', () => saveMail(f), tx('banip', 'page.applied.saved'));
          }}
        >
          {busy === 'save' && <LoaderCircleIcon className="animate-spin" />}
          {tx('banip', 'advanced.mail.save')}
        </Button>
        <Button
          size="sm"
          variant="outline"
          disabled={busy !== undefined}
          onClick={() => {
            run('test', testMail, tx('banip', 'advanced.mail.testSent'));
          }}
        >
          {tx('banip', 'advanced.mail.test')}
        </Button>
      </div>
      {note !== undefined && <p className="text-xs text-muted-foreground">{note}</p>}
    </section>
  );
}

const tabOf = (name: OptionName): TabId => {
  for (const [tab, groups] of Object.entries(FIELDS) as [TabId, (typeof FIELDS)[TabId]][])
    if (groups.some((g) => g.fields.some((f) => f.name === name))) return tab;
  return name === LOG_OPTION ? 'logging' : 'general';
};

export function AdvancedSheet({
  c,
  onClose,
  onSave,
  onChanged,
}: {
  c: BanipConfig;
  onClose: () => void;
  onSave: (changes: Options) => void;
  onChanged: () => void;
}): ReactElement {
  const id = useId();
  const names: OptionName[] = [
    ...Object.values(FIELDS).flatMap((g) => g.flatMap((x) => x.fields.map((f) => f.name))),
    LOG_OPTION,
  ];
  const saved: Options = {};
  for (const n of names) saved[n] = c.options?.[n] ?? null;
  const [o, setO] = useState<Options>(saved);
  const [tab, setTab] = useState<TabId>('general');
  const set = (n: OptionName, v: OptionValue): void => {
    setO((x) => ({ ...x, [n]: v }));
  };
  const feeds = new Set((c.catalogue ?? []).map((f) => f.name));
  const errors: Partial<Record<OptionName, string>> = {};
  for (const n of names) {
    const v = o[n] ?? null;
    const e = checkValue(n, v, { feeds });
    // an address that's only wrong by its leading zeros says how to write it
    const spec: OptionSpec = OPTIONS[n];
    const zeros = e === 'format' && spec.check === 'address' && typeof v === 'string' ? leadingZerosError(v) : undefined;
    if (e !== null) errors[n] = zeros ?? ERR[e] ?? e;
  }
  const split = Number(effective(o, 'ban_splitsize'));
  if (split > 0 && split < 512) errors.ban_splitsize = tx('banip', 'advanced.splitsize.error');
  const wrong = new Set(Object.keys(errors).map((k) => tabOf(k as OptionName)));
  const changes = optionChanges(saved, o);
  const count = Object.keys(changes).length;
  const invalid = Object.keys(errors).length > 0;
  return (
    <Sheet
      open
      onOpenChange={(x) => {
        if (!x) onClose();
      }}
    >
      <SheetContent aria-describedby={`${id}-desc`} className="sm:max-w-2xl">
        <div className="pt-4">
          <div className="px-6">
            <SheetTitle className="pr-8">{tx('banip', 'advanced.title')}</SheetTitle>
            <SheetDescription id={`${id}-desc`} className="mt-0.5 text-xs">
              {tx('banip', 'advanced.description')}
            </SheetDescription>
          </div>
          <Tabs
            label={tx('banip', 'advanced.tabs')}
            prefix="banip-adv"
            value={tab}
            onChange={setTab}
            className="mt-3 px-6"
            items={TABS.map((t) => ({
              id: t.id,
              label: (
                <span className="flex items-center gap-1.5">
                  <t.icon className="size-3.5" aria-hidden="true" />
                  {t.label}
                  {wrong.has(t.id) && (
                    <>
                      <span className="size-1.5 rounded-full bg-destructive" aria-hidden="true" />
                      <span className="sr-only">{tx('banip', 'advanced.tab.problem')}</span>
                    </>
                  )}
                </span>
              ),
            }))}
          />
        </div>
        <div className="flex-1 overflow-y-auto">
          {/* each tab's content only while it's shown: the Email tab asks the router for its account as it opens */}
          {TABS.map((t) => (
            <TabPanel key={t.id} prefix="banip-adv" id={t.id} value={tab} className="flex flex-col gap-6 px-6 py-5">
              {tab === t.id && (
                <>
                  {t.id === 'general' && c.runtime !== null && c.runtime !== undefined && (
                    <p className="text-xs text-muted-foreground">
                      {tx('banip', 'advancedSheet.banIPFound')}{' '}
                      {c.runtime.devices.length > 0 ? c.runtime.devices.join(', ') : tx('banip', 'advanced.found.noDevice')} (
                      {c.runtime.interfaces.length > 0
                        ? c.runtime.interfaces.join(', ')
                        : tx('banip', 'advanced.found.noInterface')}
                      )
                      {c.runtime.uplink.length > 0
                        ? tx('banip', 'advancedSheet.itsOwnAddresses', { value: c.runtime.uplink.join(', ') })
                        : ''}
                      {tx('banip', 'advancedSheet.itsTableHas')}{' '}
                      {c.runtime.counts !== null && c.runtime.counts !== undefined
                        ? tx('banip', 'advancedSheet.chainsSetsAndRules', {
                            chains: String(c.runtime.counts.chains),
                            sets: String(c.runtime.counts.sets),
                            rules: String(c.runtime.counts.rules),
                          })
                        : tx('banip', 'advancedSheet.nothingLoaded')}
                      {tx('banip', 'advancedSheet.itUses')} {String(c.runtime.system.cores)}{' '}
                      {tx('banip', 'advancedSheet.coresAnd')} {c.runtime.system.fetch ?? tx('banip', 'advanced.found.noFetch')}.
                    </p>
                  )}
                  {FIELDS[t.id].map((g) => (
                    <section key={g.title} className="flex flex-col gap-4">
                      <h3 className="text-sm font-semibold">{g.title}</h3>
                      {g.fields.map((d) => (
                        <Row key={d.name} def={d} o={o} saved={saved} c={c} set={set} error={errors[d.name]} />
                      ))}
                      {g.logTerms === true && <LogTerms o={o} set={set} />}
                    </section>
                  ))}
                  {t.id === 'firewall' && (c.managed?.wireguard.length ?? 0) > 0 && (
                    <p className="text-xs text-muted-foreground">
                      <T
                        ns="banip"
                        k="advancedSheet.alwaysLetThroughByMilkFlintUDPWireGuard"
                        values={{ value: c.managed?.wireguard.join(', ') }}
                      />
                    </p>
                  )}
                  {t.id === 'downloads' && <CustomFile c={c} onChanged={onChanged} />}
                  {t.id === 'email' && <MailAccountForm c={c} onChanged={onChanged} />}
                </>
              )}
            </TabPanel>
          ))}
        </div>
        <div className="flex items-center justify-between gap-3 border-t px-6 py-3">
          <p className="text-xs text-muted-foreground">
            {invalid
              ? tx('banip', 'advanced.footer.invalid')
              : count === 0
                ? tx('banip', 'advanced.footer.none')
                : tx('banip', 'advanced.footer.count', { count })}
          </p>
          <div className="flex gap-2">
            <Button variant="ghost" onClick={onClose}>
              {tx('common', 'cancel')}
            </Button>
            <Button
              disabled={invalid || count === 0}
              onClick={() => {
                onSave(changes);
              }}
            >
              {tx('common', 'saveApply')}
            </Button>
          </div>
        </div>
      </SheetContent>
    </Sheet>
  );
}
