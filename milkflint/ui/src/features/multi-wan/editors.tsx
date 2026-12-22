import { useState, type ReactElement } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { SwitchRow } from '../firewall/parts';
import { label, newLine, lineError, ruleError, type WanLine, type WanRule } from './model';

function Field({
  title,
  value,
  change,
  numeric = false,
  placeholder,
}: {
  title: string;
  value: string;
  change: (v: string) => void;
  numeric?: boolean;
  placeholder?: string;
}): ReactElement {
  return (
    <label className="grid min-w-0 gap-1.5 text-sm font-medium">
      {title}
      <Input
        className="font-mono font-normal"
        value={value}
        autoCapitalize="none"
        spellCheck={false}
        placeholder={placeholder}
        inputMode={numeric ? 'numeric' : 'text'}
        onChange={(e) => {
          change(e.target.value);
        }}
      />
    </label>
  );
}
interface Editor<T> {
  initial: T;
  onSave: (value: T) => void;
  onClose: () => void;
  onRemove?: () => void;
}
function Actions({ valid, save, close }: { valid: boolean; save: () => void; close: () => void }): ReactElement {
  return (
    <>
      <Button variant="ghost" onClick={close}>
        Cancel
      </Button>
      <Button disabled={!valid} onClick={save}>
        Done
      </Button>
    </>
  );
}
function remove(onRemove: (() => void) | undefined) {
  return (
    onRemove && (
      <Button variant="ghost" className="text-destructive" onClick={onRemove}>
        Remove
      </Button>
    )
  );
}
export function LinkEditor({
  initial,
  onClose,
  onSave,
  onRemove,
  choices,
}: { choices: WanLine[] } & Editor<WanLine>): ReactElement {
  const [link, set] = useState(initial);
  const error = lineError(link);
  const number = (
    key: keyof Pick<WanLine, 'interval' | 'timeout' | 'reliability' | 'down' | 'up' | 'weight' | 'tier'>,
    title: string,
  ) => (
    <Field
      numeric
      title={title}
      value={link[key]}
      change={(v) => {
        set({ ...link, [key]: v });
      }}
    />
  );
  return (
    <EditorSheet
      title={onRemove ? 'Edit ' + label(link) : 'Add an internet link'}
      description="Changes stay in your draft until you save the page."
      onClose={onClose}
      status={remove(onRemove)}
      actions={
        <Actions
          valid={error === undefined}
          close={onClose}
          save={() => {
            onSave(link);
          }}
        />
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5 text-sm">
        {!onRemove && (
          <div className="grid gap-2">
            <span className="font-medium">Connection</span>
            <Select
              value={link.name}
              onValueChange={(v) => {
                const next = choices.find((l) => l.name === v);
                if (next) set(next);
              }}
            >
              <SelectTrigger aria-label="Connection">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {choices.map((l) => (
                  <SelectItem value={l.name} key={l.name}>
                    {label(l)} · {l.port.length > 0 ? 'New Ethernet WAN (DHCP)' : l.family.toUpperCase()}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )}
        {link.port.length > 0 ? (
          <p className="rounded-lg bg-warning-subtle p-3 text-warning-foreground">
            Keep {label(link)} unplugged until you save. It leaves your home network and requests an IPv4 address from a second
            modem. Use Wi-Fi or another port for setup.
          </p>
        ) : (
          <Segmented
            label="Address family"
            value={link.family}
            options={[
              { value: 'ipv4', label: 'IPv4' },
              { value: 'ipv6', label: 'IPv6' },
            ]}
            onChange={(family) => {
              const v = newLine(link.name, family).targets;
              set({ ...link, family, targets: v });
            }}
          />
        )}
        <div className="grid gap-2">
          <h3 className="font-semibold">Health checks</h3>
          <p className="text-muted-foreground">
            The router pings these addresses through this link. Choose targets on different networks so a single outage won’t take
            the link offline.
          </p>
        </div>
        <Field
          title="Ping targets, separated by spaces"
          value={link.targets}
          change={(v) => {
            set({ ...link, targets: v });
          }}
        />
        <div className="grid grid-cols-2 gap-4">
          {number('reliability', 'Replies needed')}
          {number('interval', 'Check every (s)')}
          {number('timeout', 'Timeout (s)')}
          {number('down', 'Misses to fail over')}
          {number('up', 'Passes to recover')}
        </div>
        {error !== undefined && (
          <p className="text-destructive" role="alert">
            {error}
          </p>
        )}
      </div>
    </EditorSheet>
  );
}

export function RuleEditor({ initial, onClose, onSave, onRemove, links }: Editor<WanRule> & { links: WanLine[] }): ReactElement {
  const [rule, set] = useState(initial);
  const issue = ruleError(rule, links);
  return (
    <EditorSheet
      title={onRemove ? 'Edit traffic rule' : 'Add traffic rule'}
      description="The first matching rule decides where a new connection goes."
      onClose={onClose}
      status={remove(onRemove)}
      actions={
        <Actions
          valid={issue === undefined}
          close={onClose}
          save={() => {
            onSave(rule);
          }}
        />
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5 text-sm">
        <div className="grid gap-2">
          <span className="font-medium">Send through</span>
          <Select
            value={rule.link}
            onValueChange={(v) => {
              const link = links.find((l) => l.name === v);
              if (link) set({ ...rule, link: v, family: link.family });
            }}
          >
            <SelectTrigger aria-label="Send through">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {links.map((l) => (
                <SelectItem value={l.name} key={l.name}>
                  {label(l)} · {l.family.toUpperCase()}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="grid gap-2">
          <Field
            title="Source address or subnet"
            placeholder="Any device"
            value={rule.source}
            change={(v) => {
              set({ ...rule, source: v.trim() });
            }}
          />
          <p className="text-xs text-muted-foreground">
            Use a reserved address to match a device, or a network such as{' '}
            {rule.family === 'ipv4' ? '192.168.1.0/24' : 'fd00::/64'}.
          </p>
        </div>
        <Field
          title="Destination address or subnet"
          placeholder="Anywhere"
          value={rule.destination}
          change={(v) => {
            set({ ...rule, destination: v.trim() });
          }}
        />
        <Segmented
          label="Protocol"
          value={rule.proto}
          options={[
            { value: 'all', label: 'Any protocol' },
            { value: 'tcp', label: 'TCP' },
            { value: 'udp', label: 'UDP' },
          ]}
          onChange={(proto) => {
            set({ ...rule, proto, port: proto === 'all' ? '' : rule.port });
          }}
        />
        {rule.proto !== 'all' && (
          <Field
            title="Destination port or range"
            value={rule.port}
            placeholder="Any, e.g. 443 or 8000-8010"
            change={(v) => {
              set({ ...rule, port: v.trim() });
            }}
          />
        )}
        <SwitchRow
          id="mw-fallback"
          checked={rule.fallback}
          onChange={(fallback) => {
            set({ ...rule, fallback });
          }}
          title="Use other links if this one fails"
          hint="Off blocks matching traffic when this link is unavailable."
        />
        <SwitchRow
          id="mw-sticky"
          checked={rule.sticky}
          onChange={(sticky) => {
            set({ ...rule, sticky });
          }}
          title="Keep a device on the same link"
          hint="Useful when a site expects one public address for a session."
        />
        {issue !== undefined && (
          <p role="status" className="text-muted-foreground">
            {issue}
          </p>
        )}
      </div>
    </EditorSheet>
  );
}
