import { tx } from '@/i18n/core';
// The banIP page's words for the feed catalogue (/etc/banip/banip.feeds).
// Each list is grouped by what it holds and shown with its
// chance of blocking something legitimate where that's well known, and the
// presets built from them. Feeds not named here (the page's own, or a
// catalogue newer than this) still show, with banIP's own description.

export type Category = 'attackers' | 'networks' | 'compilations' | 'malware' | 'dns' | 'anonymizers' | 'spam' | 'own';

export const CATEGORIES: readonly { id: Category; title: string; text: string }[] = [
  {
    id: 'attackers',
    get title(): string {
      return tx('banip', 'category.attackers.title');
    },
    get text(): string {
      return tx('banip', 'category.attackers.text');
    },
  },
  {
    id: 'networks',
    get title(): string {
      return tx('banip', 'category.networks.title');
    },
    get text(): string {
      return tx('banip', 'category.networks.text');
    },
  },
  {
    id: 'compilations',
    get title(): string {
      return tx('banip', 'category.compilations.title');
    },
    get text(): string {
      return tx('banip', 'category.compilations.text');
    },
  },
  {
    id: 'malware',
    get title(): string {
      return tx('banip', 'category.malware.title');
    },
    get text(): string {
      return tx('banip', 'category.malware.text');
    },
  },
  {
    id: 'dns',
    get title(): string {
      return tx('banip', 'category.dns.title');
    },
    get text(): string {
      return tx('banip', 'category.dns.text');
    },
  },
  {
    id: 'anonymizers',
    get title(): string {
      return tx('banip', 'category.anonymizers.title');
    },
    get text(): string {
      return tx('banip', 'category.anonymizers.text');
    },
  },
  {
    id: 'spam',
    get title(): string {
      return tx('banip', 'category.spam.title');
    },
    get text(): string {
      return tx('banip', 'category.spam.text');
    },
  },
  {
    id: 'own',
    get title(): string {
      return tx('banip', 'category.own.title');
    },
    get text(): string {
      return tx('banip', 'category.own.text');
    },
  },
];

export type Risk = 'low' | 'some' | 'high';

export interface FeedInfo {
  category: Category;
  text: string;
  /** the chance of blocking something legitimate */
  risk: Risk;
  /** why, when it's more than low */
  riskText?: string;
  /** where a list that needs an Auth-Key (see needsKey) gets one */
  keyFrom?: { name: string; url: string };
}

export const FEED_INFO: Readonly<Record<string, FeedInfo>> = {
  cinsscore: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.cinsscore.text');
    },
    risk: 'low',
  },
  debl: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.debl.text');
    },
    risk: 'low',
  },
  turris: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.turris.text');
    },
    risk: 'low',
  },
  dshield: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.dshield.text');
    },
    risk: 'low',
  },
  bruteforceblock: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.bruteforceblock.text');
    },
    risk: 'low',
  },
  greensnow: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.greensnow.text');
    },
    risk: 'low',
  },
  binarydefense: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.binarydefense.text');
    },
    risk: 'low',
  },
  etcompromised: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.etcompromised.text');
    },
    risk: 'low',
  },
  ipsum: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.ipsum.text');
    },
    risk: 'low',
  },
  threatview: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.threatview.text');
    },
    risk: 'low',
  },
  abuseipdb: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feeds.theAddressesAbuseIPDBsUsersReportedInThe');
    },
    risk: 'low',
  },
  becyber: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.becyber.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.becyber.risk');
    },
  },
  ipthreat: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.ipthreat.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.ipthreat.risk');
    },
  },
  ipblackhole: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.ipblackhole.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.ipblackhole.risk');
    },
  },
  ipexdbl: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.ipexdbl.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.ipexdbl.risk');
    },
  },
  myip: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.myip.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.myip.risk');
    },
  },
  voip: {
    category: 'attackers',
    get text(): string {
      return tx('banip', 'feed.voip.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.voip.risk');
    },
  },
  spamhaus: {
    category: 'networks',
    get text(): string {
      return tx('banip', 'feed.spamhaus.text');
    },
    risk: 'low',
  },
  threat: {
    category: 'networks',
    get text(): string {
      return tx('banip', 'feed.threat.text');
    },
    risk: 'low',
  },
  bogon: {
    category: 'networks',
    get text(): string {
      return tx('banip', 'feed.bogon.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.bogon.risk');
    },
  },
  firehol1: {
    category: 'compilations',
    get text(): string {
      return tx('banip', 'feed.firehol1.text');
    },
    risk: 'low',
  },
  firehol2: {
    category: 'compilations',
    get text(): string {
      return tx('banip', 'feed.firehol2.text');
    },
    risk: 'low',
  },
  firehol3: {
    category: 'compilations',
    get text(): string {
      return tx('banip', 'feed.firehol3.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.firehol3.risk');
    },
  },
  firehol4: {
    category: 'compilations',
    get text(): string {
      return tx('banip', 'feed.firehol4.text');
    },
    risk: 'high',
    get riskText(): string {
      return tx('banip', 'feed.firehol4.risk');
    },
  },
  feodo: {
    category: 'malware',
    get text(): string {
      return tx('banip', 'feeds.serversThatAbuseChLinkedToBanking');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feeds.theListIsOutOfDateSome');
    },
  },
  urlhaus: {
    category: 'malware',
    get text(): string {
      return tx('banip', 'feeds.serversAbuseChsURLhausSawSpreadingMalware');
    },
    risk: 'low',
  },
  threatfox: {
    category: 'malware',
    get text(): string {
      return tx('banip', 'feeds.serversAbuseChsThreatFoxUsersReportedRecently');
    },
    risk: 'low',
    keyFrom: { name: 'abuse.ch', url: 'https://auth.abuse.ch/' },
  },
  webclient: {
    category: 'malware',
    get text(): string {
      return tx('banip', 'feeds.fireHOLsListOfAddressesWebBrowsersShould');
    },
    risk: 'low',
  },
  hagezi: {
    category: 'malware',
    get text(): string {
      return tx('banip', 'feeds.hagezisThreatAddressesMalwarePhishingScams');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.hagezi.risk');
    },
  },
  doh: {
    category: 'dns',
    get text(): string {
      return tx('banip', 'feed.doh.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.doh.risk');
    },
  },
  dns: {
    category: 'dns',
    get text(): string {
      return tx('banip', 'feed.dns.text');
    },
    risk: 'high',
    get riskText(): string {
      return tx('banip', 'feed.dns.risk');
    },
  },
  tor: {
    category: 'anonymizers',
    get text(): string {
      return tx('banip', 'feed.tor.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.tor.risk');
    },
  },
  proxy: {
    category: 'anonymizers',
    get text(): string {
      return tx('banip', 'feed.proxy.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.proxy.risk');
    },
  },
  vpn: {
    category: 'anonymizers',
    get text(): string {
      return tx('banip', 'feed.vpn.text');
    },
    risk: 'high',
    get riskText(): string {
      return tx('banip', 'feed.vpn.risk');
    },
  },
  vpndc: {
    category: 'anonymizers',
    get text(): string {
      return tx('banip', 'feed.vpndc.text');
    },
    risk: 'high',
    get riskText(): string {
      return tx('banip', 'feed.vpndc.risk');
    },
  },
  uceprotect1: {
    category: 'spam',
    get text(): string {
      return tx('banip', 'feed.uceprotect1.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.uceprotect1.risk');
    },
  },
  uceprotect2: {
    category: 'spam',
    get text(): string {
      return tx('banip', 'feed.uceprotect2.text');
    },
    risk: 'high',
    get riskText(): string {
      return tx('banip', 'feed.uceprotect2.risk');
    },
  },
  uceprotect3: {
    category: 'spam',
    get text(): string {
      return tx('banip', 'feed.uceprotect3.text');
    },
    risk: 'high',
    get riskText(): string {
      return tx('banip', 'feed.uceprotect3.risk');
    },
  },
  backscatterer: {
    category: 'spam',
    get text(): string {
      return tx('banip', 'feed.backscatterer.text');
    },
    risk: 'some',
    get riskText(): string {
      return tx('banip', 'feed.uceprotect1.risk');
    },
  },
};

/** banIP's own feeds the page treats apart: countries and networks by number (ASN) */
export const SPECIAL_FEEDS = ['country', 'asn'] as const;

export type PresetId = 'off' | 'recommended' | 'strict' | 'custom';

export interface Preset {
  id: PresetId;
  title: string;
  text: string;
  feeds: readonly string[];
}

const RECOMMENDED = ['cinsscore', 'debl', 'turris', 'spamhaus'];

export const PRESETS: readonly Preset[] = [
  {
    id: 'off',
    get title(): string {
      return tx('banip', 'state.off.label');
    },
    get text(): string {
      return tx('banip', 'preset.off.text');
    },
    feeds: [],
  },
  {
    id: 'recommended',
    get title(): string {
      return tx('banip', 'preset.recommended.title');
    },
    get text(): string {
      return tx('banip', 'preset.recommended.text');
    },
    feeds: RECOMMENDED,
  },
  {
    id: 'strict',
    get title(): string {
      return tx('banip', 'preset.strict.title');
    },
    get text(): string {
      return tx('banip', 'preset.strict.text');
    },
    feeds: [
      ...RECOMMENDED,
      'firehol1',
      'dshield',
      'etcompromised',
      'bruteforceblock',
      'ipsum',
      'threatview',
      'threat',
      'webclient',
      'hagezi',
    ],
  },
  {
    id: 'custom',
    get title(): string {
      return tx('banip', 'preset.custom.title');
    },
    get text(): string {
      return tx('banip', 'preset.custom.text');
    },
    feeds: [],
  },
];

export function infoOf(name: string): FeedInfo | undefined {
  return FEED_INFO[name];
}
