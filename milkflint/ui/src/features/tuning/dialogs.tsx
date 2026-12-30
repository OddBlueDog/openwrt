import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Performance tuning's dialogs: what a save that turns hardware offloading
// (WED) on or off changes besides, and what Restore defaults puts back.
import type { ReactElement } from 'react';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { formatBitrate } from '@/lib/format';
import { NO_SPLIT_GSO_KBIT } from '../sqm/gso';
import { isSubnetShaper } from '../wifi-guest/guest';
import { aqlTotalValue, ecnDropLabel, l4sLabel, retriesLabel, rxDelayLabel, voAggrLabel } from './knobs';
import {
  aqlLabel,
  aqlTotalLabel,
  defaults,
  priorityLabel,
  forwardingSettings,
  groChanged,
  groLabels,
  queueSwitch,
  sizeLabel,
  steeringOptions,
  type TuningData,
} from './model';
import { speedsText, wedEffects, wedRestores } from './wed';

/** "Smart Queue on eth1 (600 / 60 Mbit/s)", "a subnet’s speed limit (25 Mbit/s down)" */
function queueText(q: { device: string; download: number; upload: number }): string {
  // on a guest network's bridge the queue's upload is what its devices download
  const speeds = isSubnetShaper(q.device) ? speedsText(q.upload, q.download) : speedsText(q.download, q.upload);
  const what = isSubnetShaper(q.device)
    ? tx('tuning', 'dialogs.aSubnetsSpeedLimit')
    : tx('tuning', 'wedDialog.queue.smartQueue', { device: q.device });
  return speeds === '' ? what : `${what} (${speeds})`;
}

/** "The speed limit of 1 device", "The speed limits of 3 devices" */
function devicesLimited(n: number): string {
  return n === 1
    ? tx('tuning', 'dialogs.theSpeedLimitOf1Device')
    : tx('tuning', 'dialogs.theSpeedLimitsOfDevices', { n: String(n) });
}

/** What connections the hardware forwards pass by, in the words of the pages that set it. */
const passedBy = (): string[] => [
  tx('tuning', 'wedDialog.passedBy.smartQueue'),
  tx('tuning', 'dialogs.trafficPrioritiesItsRulesSeeNothingOf'),
  tx('tuning', 'wedDialog.passedBy.aql'),
  tx('tuning', 'wedDialog.passedBy.airtime'),
  tx('tuning', 'wedDialog.passedBy.priorityMap'),
  tx('tuning', 'wedDialog.passedBy.sends'),
  tx('tuning', 'wedDialog.passedBy.steering'),
  tx('tuning', 'wedDialog.passedBy.rates'),
];

/**
 * Before a save that turns hardware offloading with WED on or off: what it
 * changes besides, what stops applying, and the restart it takes.
 */
export function WedDialog({
  to,
  data,
  onCancel,
  onSave,
}: {
  /** turning it on or off; undefined: closed */
  to: boolean | undefined;
  data: TuningData;
  onCancel: () => void;
  onSave: (restart: boolean) => void;
}): ReactElement {
  const effects = wedEffects(data.wed);
  const restores = wedRestores(data.wed);
  return (
    <Dialog
      open={to !== undefined}
      onOpenChange={(open) => {
        if (!open) onCancel();
      }}
    >
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{to === true ? tx('tuning', 'wedDialog.titleOn') : tx('tuning', 'wedDialog.titleOff')}</DialogTitle>
          <DialogDescription>
            {to === true ? tx('tuning', 'wedDialog.descriptionOn') : tx('tuning', 'wedDialog.descriptionOff')}
          </DialogDescription>
        </DialogHeader>
        {to === true ? (
          <div className="flex flex-col gap-3 text-sm">
            <div>
              <p className="font-medium">{tx('tuning', 'wedDialog.turnedOff')}</p>
              <ul className="list-disc pl-5 text-muted-foreground">
                {effects.queues.length === 0 && effects.deviceLimits === 0 ? (
                  <li>{tx('tuning', 'dialogs.nothingSmartQueueAndTheSpeedLimits')}</li>
                ) : (
                  effects.queues.map((q) => <li key={q.section}>{queueText(q)}</li>)
                )}
                {effects.deviceLimits > 0 && (
                  <li>
                    <T
                      ns="tuning"
                      k="dialogs.allDevicesKeptAndNotAppliedWhile"
                      values={{ value: devicesLimited(effects.deviceLimits) }}
                    />
                  </li>
                )}
              </ul>
            </div>
            {(effects.offload || effects.offloadHw) && (
              <div>
                <p className="font-medium">{tx('tuning', 'wedDialog.turnedOn')}</p>
                <ul className="list-disc pl-5 text-muted-foreground">
                  {effects.offload && <li>{tx('tuning', 'wedDialog.offload')}</li>}
                  {effects.offloadHw && <li>{tx('tuning', 'wedDialog.offloadHw')}</li>}
                </ul>
              </div>
            )}
            <div>
              <p className="font-medium">{tx('tuning', 'wedDialog.passedByTitle')}</p>
              <ul className="list-disc pl-5 text-muted-foreground">
                {passedBy().map((line) => (
                  <li key={line}>{line}</li>
                ))}
              </ul>
            </div>
            <p className="text-muted-foreground">{tx('tuning', 'wedDialog.unchanged')}</p>
          </div>
        ) : (
          <div className="flex flex-col gap-3 text-sm">
            <div>
              <p className="font-medium">{tx('tuning', 'wedDialog.putBack')}</p>
              <ul className="list-disc pl-5 text-muted-foreground">
                {restores.queues.map((q) => (
                  <li key={q.section}>
                    <T
                      ns="tuning"
                      k="dialogs.withItsSettings"
                      values={{
                        value: isSubnetShaper(q.device)
                          ? tx('tuning', 'dialogs.aSubnetsSpeedLimit')
                          : tx('tuning', 'wedDialog.queue.smartQueue', { device: q.device }),
                      }}
                    />
                  </li>
                ))}
                {restores.offloadHw === false && <li>{tx('tuning', 'wedDialog.putBackHw')}</li>}
                {restores.deviceLimits > 0 && (
                  <li>
                    <T ns="tuning" k="dialogs.allDevicesAppliedAgain" values={{ value: devicesLimited(restores.deviceLimits) }} />
                  </li>
                )}
                {restores.queues.length === 0 && restores.offloadHw === undefined && restores.deviceLimits === 0 && (
                  <li>{tx('tuning', 'wedDialog.nothingElse')}</li>
                )}
              </ul>
            </div>
          </div>
        )}
        <p className="text-sm text-muted-foreground">{tx('tuning', 'wedDialog.restart')}</p>
        <DialogFooter>
          <Button variant="ghost" onClick={onCancel}>
            {tx('common', 'cancel')}
          </Button>
          <Button
            variant="outline"
            onClick={() => {
              onSave(false);
            }}
          >
            {tx('tuning', 'wedDialog.saveLater')}
          </Button>
          <Button
            onClick={() => {
              onSave(true);
            }}
          >
            {tx('tuning', 'wedDialog.saveRestart')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Before Restore defaults: each setting's default, and what it is now where that differs. */
export function RestoreDialog({
  open,
  data,
  dirty,
  onCancel,
  onRestore,
}: {
  open: boolean;
  data: TuningData | undefined;
  /** the page has unsaved changes, which restoring drops */
  dirty: boolean;
  onCancel: () => void;
  onRestore: () => void;
}): ReactElement {
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => {
        if (!o) onCancel();
      }}
    >
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{tx('tuning', 'restore.title')}</DialogTitle>
          <DialogDescription>{tx('tuning', 'dialogs.wiFiAndTheInternetStayUp')}</DialogDescription>
        </DialogHeader>
        {data !== undefined && (
          <ul className="flex flex-col gap-2 text-sm">
            <RestoreItem
              label={tx('tuning', 'restore.aql')}
              to={aqlLabel(defaults)}
              from={data.form.aql === 'default' ? undefined : aqlLabel(data.form)}
            />
            <RestoreItem
              label={tx('tuning', 'restore.aqlTotal')}
              to={aqlTotalLabel(defaults)}
              from={
                aqlTotalValue(data.form.aqlTotal, data.form.aqlTotalCustom) === undefined && data.form.aql === 'default'
                  ? undefined
                  : aqlTotalLabel(data.form)
              }
            />
            <RestoreItem
              label={tx('tuning', 'now.retries')}
              to={retriesLabel(defaults.retries)}
              from={data.form.retries === defaults.retries ? undefined : retriesLabel(data.form.retries)}
            />
            <RestoreItem
              label={tx('tuning', 'aql.voAggr.label')}
              to={voAggrLabel(defaults.voAggr)}
              from={data.form.voAggr === defaults.voAggr ? undefined : voAggrLabel(data.form.voAggr)}
            />
            <RestoreItem
              label={tx('tuning', 'now.steering')}
              to={steeringOptions[defaults.steering].label}
              from={data.form.steering === defaults.steering ? undefined : steeringOptions[data.form.steering].label}
            />
            <RestoreItem
              label={tx('tuning', 'steering.priority.label')}
              to={priorityLabel(defaults.priority)}
              from={data.form.priority === defaults.priority ? undefined : priorityLabel(data.form.priority)}
            />
            <RestoreItem
              label={tx('tuning', 'restore.l4s')}
              to={l4sLabel(defaults.l4s, data.sqm?.targetMs ?? null)}
              from={data.form.l4s === defaults.l4s ? undefined : l4sLabel(data.form.l4s, data.sqm?.targetMs ?? null)}
            />
            <RestoreItem
              label={tx('tuning', 'cpu.rxDelay.label')}
              to={rxDelayLabel(defaults.rxDelay)}
              from={data.form.rxDelay === defaults.rxDelay ? undefined : rxDelayLabel(data.form.rxDelay)}
            />
            {data.form.pdmaStag && (
              <RestoreItem
                label={tx('tuning', 'dialogs.letRSSSpreadWhatTheLANPorts')}
                to={tx('tuning', 'restore.Off')}
                from={tx('tuning', 'restore.On')}
              />
            )}
            {data.form.rxDimPerRing && (
              <RestoreItem
                label={tx('tuning', 'dialogs.eachReceiveRingPicksItsOwnInterrupt')}
                to={tx('tuning', 'restore.Off')}
                from={tx('tuning', 'restore.On')}
              />
            )}
            {data.form.qdmaTxDim && (
              <RestoreItem
                label={tx('tuning', 'dialogs.sendCompleteInterruptsFollowSendingsOwnModeration')}
                to={tx('tuning', 'restore.Off')}
                from={tx('tuning', 'restore.On')}
              />
            )}
            <RestoreItem
              label={tx('tuning', 'restore.ecnDrop')}
              to={ecnDropLabel(defaults.ecnDrop)}
              from={data.form.ecnDrop === defaults.ecnDrop ? undefined : ecnDropLabel(data.form.ecnDrop)}
            />
            {data.firewall !== undefined && (
              <RestoreItem
                label={tx('tuning', 'offload.software.label')}
                to={tx('tuning', 'restore.On')}
                from={data.form.offload ? undefined : tx('common', 'disabled')}
              />
            )}
            {data.form.wed && (
              <RestoreItem
                label={tx('tuning', 'offload.wed.label')}
                to={tx('tuning', 'restore.OffWithARestartYouReAsked')}
                from={tx('tuning', 'restore.On')}
              />
            )}
            {forwardingSettings.map(({ id, label }) =>
              data.form[id] ? null : (
                <RestoreItem key={id} label={label} to={tx('tuning', 'restore.On')} from={tx('tuning', 'restore.Off')} />
              ),
            )}
            {!data.form.indexedTokens && (
              <RestoreItem
                label={tx('tuning', 'dialogs.indexedWiFiTXTokens')}
                to={tx('tuning', 'restore.OnAtTheNextRouterRestartWhen')}
                from={tx('tuning', 'restore.Off')}
              />
            )}
            {queueSwitch(defaults, data) !== undefined && (
              <RestoreItem
                label={tx('tuning', 'gro.now.smartQueue')}
                to={tx('tuning', 'restore.MultiQueueCake')}
                from={tx('tuning', 'restore.SingleQueueCake')}
              />
            )}
            {groChanged(data.form) && (
              <>
                <RestoreItem
                  label="GRO"
                  to={groLabels[defaults.gro]}
                  from={data.form.gro === defaults.gro ? undefined : groLabels[data.form.gro]}
                />
                <RestoreItem
                  label={tx('tuning', 'gro.udpFwd.label')}
                  to={tx('tuning', 'restore.Automatic')}
                  from={
                    data.form.udpFwd === defaults.udpFwd
                      ? undefined
                      : data.form.udpFwd === 'on'
                        ? tx('common', 'enabled')
                        : tx('common', 'disabled')
                  }
                />
                <RestoreItem
                  label={tx('tuning', 'gro.max.label')}
                  to={tx('tuning', 'restore.Automatic')}
                  from={data.form.groMax === '' ? undefined : sizeLabel(data.form.groMax)}
                />
                <RestoreItem
                  label={tx('tuning', 'dialogs.smartQueueKeepsGroupedPacketsWhole')}
                  to={tx('tuning', 'restore.automaticFrom', {
                    value: formatBitrate(NO_SPLIT_GSO_KBIT[defaults.priority] * 1000),
                  })}
                  from={
                    data.form.whole === defaults.whole
                      ? undefined
                      : data.form.whole === 'on'
                        ? tx('tuning', 'gro.whole.on')
                        : tx('tuning', 'gro.whole.never')
                  }
                />
              </>
            )}
          </ul>
        )}
        {dirty && <p className="text-sm text-muted-foreground">{tx('tuning', 'restore.dirty')}</p>}
        <DialogFooter>
          <Button variant="ghost" onClick={onCancel}>
            {tx('common', 'cancel')}
          </Button>
          <Button onClick={onRestore}>{tx('tuning', 'now.restore')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function RestoreItem({ label, to, from }: { label: string; to: string; from: string | undefined }): ReactElement {
  return (
    <li className="flex flex-col">
      <span>
        <span className="font-medium">{label}:</span> {to}
      </span>
      <span className="text-xs text-muted-foreground">
        {from === undefined ? tx('tuning', 'restore.already') : tx('tuning', 'restore.now', { from })}
      </span>
    </li>
  );
}
