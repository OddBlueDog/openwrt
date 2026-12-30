import { tx } from '@/i18n/core';
// The Startup page's model: the services in /etc/init.d as rpcd's rc list
// gives them, what the common ones do, what stopping one the router can't
// do without would do, and /etc/rc.local as LuCI saves it.
import { z } from 'zod';

/** One script in rc list's reply. */
export interface RcEntry {
  /** Its place in the start order (/etc/rc.d/S<start><name>); none while it's turned off at boot. */
  start?: number | undefined;
  stop?: number | undefined;
  enabled: boolean;
  /** Whether procd runs it now; only for services procd keeps running. */
  running?: boolean | undefined;
}

export interface Service {
  name: string;
  start: number | undefined;
  enabled: boolean;
  running: boolean | undefined;
}

/** In start order, then by name, as LuCI lists them; those without a start number (turned off) last. */
export function servicesOf(list: Readonly<Record<string, RcEntry>>): Service[] {
  return Object.entries(list)
    .map(([name, e]) => ({ name, start: e.start, enabled: e.enabled, running: e.running }))
    .sort((a, b) => {
      const order = (a.start ?? Infinity) - (b.start ?? Infinity);
      return order !== 0 && !Number.isNaN(order) ? order : a.name.localeCompare(b.name);
    });
}

// what the router's own services do, in a line
const what: Readonly<Record<string, string>> = {
  get adguardhome(): string {
    return tx('startup', 'model.adGuardHomeBlocksAdsAndTrackersFor');
  },
  get banip(): string {
    return tx('startup', 'model.banIPBlocksKnownBadAddresses');
  },
  get boot(): string {
    return tx('startup', 'model.setsTheRouterUpAsItStarts');
  },
  get bootcount(): string {
    return tx('startup', 'model.countsTheStartsForAFailedUpgrade');
  },
  get cron(): string {
    return tx('startup', 'model.runsScheduledTasks');
  },
  get ddns(): string {
    return tx('startup', 'model.dynamicDNSKeepsYourHostnamesPointingAt');
  },
  get dnsmasq(): string {
    return tx('startup', 'model.handsOutAddressesDHCPAndAnswersNames');
  },
  get dnsproxy(): string {
    return tx('startup', 'model.encryptedDNSToYourDNSProvider');
  },
  get done(): string {
    return tx('startup', 'model.runsEtcRcLocalOnceTheRouter');
  },
  get dropbear(): string {
    return tx('startup', 'model.sSHACommandLineOnTheRouter');
  },
  get firewall(): string {
    return tx('startup', 'model.loadsTheFirewallsRules');
  },
  get gpio_switch(): string {
    return tx('startup', 'model.setsTheBoardsSwitchesAndPins');
  },
  get led(): string {
    return tx('startup', 'model.setsTheLights');
  },
  get log(): string {
    return tx('startup', 'model.keepsTheSystemLog');
  },
  get mwan3(): string {
    return tx('startup', 'model.multiWANChecksEachInternetLinkAnd');
  },
  get mesh11sd(): string {
    return tx('startup', 'model.80211sWirelessMeshBackhaul');
  },
  get miniupnpd(): string {
    return tx('startup', 'model.uPnPLetsGamesAndAppsOpenPorts');
  },
  get network(): string {
    return tx('startup', 'model.everyNetworkInternetLANWiFisBridges');
  },
  get nlbwmon(): string {
    return tx('startup', 'model.countsEachDevicesDataUse');
  },
  get odhcpd(): string {
    return tx('startup', 'model.handsOutIPv6AddressesDHCPv6RouterAdverts');
  },
  get packet_steering(): string {
    return tx('startup', 'model.spreadsNetworkWorkOverTheCPUCores');
  },
  get rpcd(): string {
    return tx('startup', 'model.answersThisPageAndLuCI');
  },
  get sqm(): string {
    return tx('startup', 'model.smartQueueKeepsDelayDownUnderLoad');
  },
  get sysctl(): string {
    return tx('startup', 'model.appliesKernelSettings');
  },
  get sysfixtime(): string {
    return tx('startup', 'model.setsTheClockFromTheLastTime');
  },
  get sysntpd(): string {
    return tx('startup', 'model.setsTheClockFromTimeServers');
  },
  get system(): string {
    return tx('startup', 'model.hostnameTimeZoneAndLights');
  },
  get ubihealthd(): string {
    return tx('startup', 'model.checksTheFlashMemory');
  },
  get ucitrack(): string {
    return tx('startup', 'model.reloadsServicesWhenTheirSettingsChange');
  },
  get uhttpd(): string {
    return tx('startup', 'model.theWebServerForThisPageAnd');
  },
  get usteer(): string {
    return tx('startup', 'model.wiFiRoamingHelperSharesNeighbourReports');
  },
  get umount(): string {
    return tx('startup', 'model.unmountsStorageAsTheRouterShutsDown');
  },
  get urandom_seed(): string {
    return tx('startup', 'model.savesRandomnessForTheNextStart');
  },
  get urngd(): string {
    return tx('startup', 'model.gathersRandomnessForEncryption');
  },
  get wpad(): string {
    return tx('startup', 'model.wiFiHostapdNetworksAndPasswords');
  },
  // MilkFlint's own (source/feed/milkflint-ui/files/features/*/init)
  get 'milkflint-adguardhome'(): string {
    return tx('startup', 'model.sendsDevicesDNSToAdGuardHomeWhile');
  },
  get 'milkflint-airtime'(): string {
    return tx('startup', 'model.airtimeFairnessASmallerShareOfThe');
  },
  get 'milkflint-banip'(): string {
    return tx('startup', 'model.keepsBanIPsStartAndUpdatesInStep');
  },
  get 'milkflint-dashboard'(): string {
    return tx('startup', 'model.keepsHomesSensorHistory');
  },
  get 'milkflint-data-statistics'(): string {
    return tx('startup', 'model.turnsDataStatisticsNlbwmonOnAndOff');
  },
  get 'milkflint-device-control'(): string {
    return tx('startup', 'model.deviceControlsTimesAndCutOffs');
  },
  get 'milkflint-dns'(): string {
    return tx('startup', 'model.turnsEncryptedDNSDnsproxyOnAndOff');
  },
  get 'milkflint-logs'(): string {
    return tx('startup', 'model.writesTheWiFiDebugAndDNS');
  },
  get 'milkflint-network-quality'(): string {
    return tx('startup', 'model.networkQualitysProbe');
  },
  get 'milkflint-tuning'(): string {
    return tx('startup', 'model.putsPerformanceTuningsSettingsIntoEffect');
  },
  get 'milkflint-upgrade'(): string {
    return tx('startup', 'model.putsThePackagesYouAddedBackAfter');
  },
  get 'milkflint-vpn'(): string {
    return tx('startup', 'model.dNSThroughTheVPNWhenTheVPN');
  },
  get 'milkflint-wifi'(): string {
    return tx('startup', 'model.keepsTheRadarLog');
  },
};

export function describeService(name: string): string | undefined {
  return what[name];
}

// what goes when one the router can't do without stops
const needed: Readonly<Record<string, string>> = {
  get network(): string {
    return tx('startup', 'model.everyNetworkGoesDownAndThisPage');
  },
  get rpcd(): string {
    return tx('startup', 'model.thisPageAndLuCIStopWorking');
  },
  get uhttpd(): string {
    return tx('startup', 'model.thisPageAndLuCIStopAnswering');
  },
  get firewall(): string {
    return tx('startup', 'model.theFirewallsRulesComeOutSoNothing');
  },
  get dnsmasq(): string {
    return tx('startup', 'model.devicesStopGettingAddressesAndNamesDHCP');
  },
  get odhcpd(): string {
    return tx('startup', 'model.devicesStopGettingIPv6Addresses');
  },
  get wpad(): string {
    return tx('startup', 'model.wiFiGoesOff');
  },
  get dropbear(): string {
    return tx('startup', 'model.sSHStopsAnswering');
  },
  get boot(): string {
    return tx('startup', 'model.theRoutersSetupAsItStartsIs');
  },
  get system(): string {
    return tx('startup', 'model.theHostnameTimeZoneAndLightsArent');
  },
  get log(): string {
    return tx('startup', 'model.nothingIsLogged');
  },
};

/** What stopping it (or turning it off at boot) would do, for a service the router needs. */
export function consequence(name: string): string | undefined {
  return needed[name];
}

/** The file as LuCI's Local Startup saves it: Unix line ends, trimmed, one newline at the end. */
export function rcLocalText(text: string): string {
  return `${text.replace(/\r\n/g, '\n').trim()}\n`;
}

/** Local startup's form: /etc/rc.local's text. */
export const rcLocalFormSchema = z.object({ text: z.string() });
