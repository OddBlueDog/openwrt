import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { TriangleAlertIcon } from 'lucide-react';
import { useState, type ReactElement } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { SwitchRow } from '../firewall/parts';
import { label, METERED_INTERVAL, newLine, lineError, ruleError, type WanLine, type WanRule } from './model';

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
        {tx('common', 'cancel')}
      </Button>
      <Button disabled={!valid} onClick={save}>
        {tx('multi-wan', 'editors.done')}
      </Button>
    </>
  );
}
function remove(onRemove: (() => void) | undefined) {
  return (
    onRemove && (
      <Button variant="ghost" className="text-destructive" onClick={onRemove}>
        {tx('multi-wan', 'editors.remove')}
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
      title={onRemove ? tx('multi-wan', 'editors.edit') + label(link) : tx('multi-wan', 'editors.addAnInternetLink')}
      description={tx('multi-wan', 'editors.changesStayInYourDraftUntilYou')}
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
            <span className="font-medium">{tx('multi-wan', 'editors.connection')}</span>
            <Select
              value={link.name}
              onValueChange={(v) => {
                const next = choices.find((l) => l.name === v);
                if (next) set(next);
              }}
            >
              <SelectTrigger aria-label={tx('multi-wan', 'editors.connection')}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {choices.map((l) => (
                  <SelectItem value={l.name} key={l.name}>
                    {label(l)} · {l.port.length > 0 ? tx('multi-wan', 'editors.newEthernetWANDHCP') : l.family.toUpperCase()}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        )}
        {link.port.length > 0 ? (
          <Alert variant="warning" role="status">
            <TriangleAlertIcon />
            <AlertDescription>
              <p>
                <T ns="multi-wan" k="editors.keepUnpluggedUntilYouSaveItLeaves" values={{ value: label(link) }} />
              </p>
            </AlertDescription>
          </Alert>
        ) : (
          <Segmented
            label={tx('multi-wan', 'editors.addressFamily')}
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
          <h3 className="font-semibold">{tx('multi-wan', 'editors.healthChecks')}</h3>
          <p className="text-muted-foreground">{tx('multi-wan', 'editors.theRouterPingsTheseAddressesThroughThis')}</p>
        </div>
        <Field
          title={tx('multi-wan', 'editors.pingTargetsSeparatedBySpaces')}
          value={link.targets}
          change={(v) => {
            set({ ...link, targets: v });
          }}
        />
        <div className="grid grid-cols-2 gap-4">
          {number('reliability', tx('multi-wan', 'editors.repliesNeeded'))}
          {number('interval', tx('multi-wan', 'editors.checkEveryS'))}
          {number('timeout', tx('multi-wan', 'editors.timeoutS'))}
          {number('down', tx('multi-wan', 'editors.missesToFailOver'))}
          {number('up', tx('multi-wan', 'editors.passesToRecover'))}
        </div>
        {link.port === '' && (
          <SwitchRow
            id="metered"
            title={tx('multi-wan', 'editors.keepDataUseLow')}
            hint={tx('multi-wan', 'editors.forAMobileBackup')}
            checked={link.metered}
            onChange={(metered) => {
              set({ ...link, metered, interval: metered ? METERED_INTERVAL : newLine(link.name, link.family).interval });
            }}
          />
        )}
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
      title={onRemove ? tx('multi-wan', 'editors.editTrafficRule') : tx('multi-wan', 'editors.addTrafficRule')}
      description={tx('multi-wan', 'editors.theFirstMatchingRuleDecidesWhereA')}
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
          <span className="font-medium">{tx('multi-wan', 'editors.sendThrough')}</span>
          <Select
            value={rule.link}
            onValueChange={(v) => {
              const link = links.find((l) => l.name === v);
              if (link) set({ ...rule, link: v, family: link.family });
            }}
          >
            <SelectTrigger aria-label={tx('multi-wan', 'editors.sendThrough')}>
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
            title={tx('multi-wan', 'editors.sourceAddressOrSubnet')}
            placeholder={tx('multi-wan', 'editors.anyDevice')}
            value={rule.source}
            change={(v) => {
              set({ ...rule, source: v.trim() });
            }}
          />
          <p className="text-xs text-muted-foreground">
            <T
              ns="multi-wan"
              k="editors.useAReservedAddressToMatchA"
              values={{ value: rule.family === 'ipv4' ? '192.168.1.0/24' : 'fd00::/64' }}
            />
          </p>
        </div>
        <Field
          title={tx('multi-wan', 'editors.destinationAddressOrSubnet')}
          placeholder={tx('multi-wan', 'editors.anywhere')}
          value={rule.destination}
          change={(v) => {
            set({ ...rule, destination: v.trim() });
          }}
        />
        <Segmented
          label={tx('multi-wan', 'editors.protocol')}
          value={rule.proto}
          options={[
            { value: 'all', label: tx('multi-wan', 'editors.anyProtocol') },
            { value: 'tcp', label: 'TCP' },
            { value: 'udp', label: 'UDP' },
          ]}
          onChange={(proto) => {
            set({ ...rule, proto, port: proto === 'all' ? '' : rule.port });
          }}
        />
        {rule.proto !== 'all' && (
          <Field
            title={tx('multi-wan', 'editors.destinationPortOrRange')}
            value={rule.port}
            placeholder={tx('multi-wan', 'editors.anyEG443Or80008010')}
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
          title={tx('multi-wan', 'editors.useOtherLinksIfThisOneFails')}
          hint={tx('multi-wan', 'editors.offBlocksMatchingTrafficWhenThisLink')}
        />
        <SwitchRow
          id="mw-sticky"
          checked={rule.sticky}
          onChange={(sticky) => {
            set({ ...rule, sticky });
          }}
          title={tx('multi-wan', 'editors.keepADeviceOnTheSameLink')}
          hint={tx('multi-wan', 'editors.usefulWhenASiteExpectsOnePublic')}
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
