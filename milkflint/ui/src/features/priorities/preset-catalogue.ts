import { type Key, tx } from '@/i18n/core';
// The catalogue is bundled with the two on-demand choosers. Only the
// ordinary AppPreset goes into the editor, export or rule expansion.
// Sources, port direction and omissions are in docs/traffic-priorities.md.
import { bedrock, league, type AppPreset, type Service } from './priority-presets';

export const groups = ['Consoles', 'Games', 'Streaming', 'Calls & chat', 'Transfers', 'My presets'] as const;
export type Category = (typeof groups)[number];
export type Filter = Category | 'All';
export interface MenuState {
  category: Filter;
  query: string;
}
export const initialMenu: MenuState = { category: 'All', query: '' };
type Group = Exclude<Category, 'My presets'>;
type HintKey = Extract<Key<'priorities'>, `presetHint.${string}`>;

export function categoryLabel(category: Filter): string {
  switch (category) {
    case 'All':
      return tx('priorities', 'presetMenu.all');
    case 'My presets':
      return tx('priorities', 'presetMenu.myPresets');
    case 'Calls & chat':
      return tx('priorities', 'presetMenu.calls');
    case 'Consoles':
      return tx('priorities', 'presetMenu.consoles');
    case 'Games':
      return tx('priorities', 'presetMenu.games');
    case 'Streaming':
      return tx('priorities', 'presetMenu.streaming');
    case 'Transfers':
      return tx('priorities', 'presetMenu.transfers');
  }
}

interface Description {
  group: Category;
  name: string;
  aliases: string;
  hint: string;
}
export type Entry = Description & ({ item: AppPreset } | { item?: undefined });

function preset(group: Group, item: AppPreset, hint: HintKey, aliases = ''): Entry {
  return {
    group,
    item,
    get name() {
      return item.name === 'Steam game traffic' ? tx('priorities', 'presetMenu.steamGameTraffic') : item.name;
    },
    aliases,
    get hint() {
      return tx('priorities', hint);
    },
  };
}
function guide(group: Group, name: string, hint: HintKey, aliases = ''): Entry {
  return {
    group,
    get name() {
      return name === 'Game downloads' ? tx('priorities', 'presetMenu.gameDownloads') : name;
    },
    get hint() {
      return tx('priorities', hint);
    },
    aliases,
  };
}

function udp(priority: Service['priority'], ports: string, client = false): Service {
  return {
    priority,
    protocol: 'udp',
    subnet: '',
    ports: client ? '' : ports,
    ...(client ? { sourcePorts: ports } : {}),
    ...(priority === 'gaming' ? { preset: true } : { matchDscp: 0 }),
  };
}
const game = (name: string, ports: string[], hint: HintKey, aliases = '') =>
  preset('Games', { name, services: ports.map((p) => udp('gaming', p)) }, hint, aliases);
const call = (name: string, priority: 'voice' | 'video', ports: string, hint: HintKey) =>
  preset('Calls & chat', { name, services: [udp(priority, ports)] }, hint);

// NAT troubleshooting lists often include login, patching and extremely
// wide ranges. Where those are the only clues, take the user to a live
// sample instead. Never turn a guide into an empty or all-UDP service.
export const catalogue: Entry[] = [
  preset(
    'Consoles',
    { name: 'Xbox Live', services: [udp('gaming', '3074', true)] },
    'presetHint.xboxLive',
    'xbox network xbox series x s one multiplayer game pass',
  ),
  preset(
    'Consoles',
    { name: 'PlayStation Network', services: [udp('gaming', '3478-3479')] },
    'presetHint.playstationNetwork',
    'playstation 5 playstation 4 psn ps5 ps4 sony',
  ),
  guide(
    'Consoles',
    'Nintendo Switch Online',
    'presetHint.nintendoSwitchOnline',
    'nintendo online nso mario kart 8 deluxe world splatoon 3 super smash bros ultimate pokemon animal crossing switch 2',
  ),
  game('ARK', ['7777'], 'presetHint.ark', 'survival evolved ascended'),
  game(
    'Call of Duty',
    ['3074'],
    'presetHint.callOfDuty',
    'cod warzone bo6 bo7 mwii mwiii modern warfare 2 3 xbox ps5 ps4 pc steam',
  ),
  game('Counter-Strike 2', ['27015'], 'presetHint.counterStrike2', 'counter strike cs2 csgo steam source valve'),
  game('Destiny 2', ['27015-27200'], 'presetHint.destiny2', 'bungie d2 steam xbox ps5 ps4'),
  game('Factorio', ['34197'], 'presetHint.factorio'),
  game(
    'GTA Online & Red Dead Online',
    ['6672', '61455-61458'],
    'presetHint.gtaOnlineRedDeadOnline',
    'grand theft auto v gta 5 red dead redemption 2 rdr2 rockstar pc',
  ),
  game('Hytale', ['5520'], 'presetHint.hytale'),
  preset('Games', league, 'presetHint.league', 'lol riot league of legends pc'),
  preset('Games', bedrock, 'presetHint.bedrock', 'minecraft bedrock edition xbox ps5 switch'),
  game('Palworld', ['8211'], 'presetHint.palworld'),
  game('Project Zomboid', ['16262'], 'presetHint.projectZomboid', 'pz'),
  game('Rocket League', ['7000-9000'], 'presetHint.rocketLeague', 'rl epic steam pc xbox ps5 ps4'),
  game('Rust', ['28015'], 'presetHint.rust', 'facepunch'),
  game(
    'Steam game traffic',
    ['27000-27250'],
    'presetHint.steamGameTraffic',
    'valve steam deck pc dota 2 team fortress 2 tf2 cs2',
  ),
  game('Valheim', ['2456-2457'], 'presetHint.valheim', 'steam'),
  game('VALORANT', ['7000-8000', '8180-8181'], 'presetHint.valorant', 'riot valorant pc'),
  preset(
    'Games',
    { name: 'Warframe', services: ['4950', '4955'].map((p) => udp('gaming', p, true)) },
    'presetHint.warframe',
    'digital extremes',
  ),
  game('World of Tanks', ['32800-32900'], 'presetHint.worldOfTanks', 'wot wargaming'),
  game('World of Warships', ['20013-20014', '20018', '20020', '32800-32816'], 'presetHint.worldOfWarships', 'wows wargaming'),
  guide('Games', 'Apex Legends', 'presetHint.apexLegends', 'ea apex'),
  guide('Games', 'EA Sports FC', 'presetHint.eaSportsFc', 'fifa eafc fc 25 26 27 ultimate team clubs'),
  guide('Games', 'Fortnite', 'presetHint.fortnite', 'epic games battle royale'),
  guide('Games', 'Overwatch 2', 'presetHint.overwatch2', 'ow2 blizzard battle net'),
  guide('Games', 'Rainbow Six Siege', 'presetHint.rainbowSixSiege', 'r6 siege x ubisoft tom clancy'),
  guide('Games', 'Roblox', 'presetHint.roblox', 'roblox'),
  guide('Games', 'Marvel Rivals', 'presetHint.marvelRivals'),
  guide('Games', 'Battlefield 6', 'presetHint.battlefield6', 'bf6 ea redsec'),
  guide('Games', 'iRacing', 'presetHint.iracing', 'sim racing'),
  preset(
    'Streaming',
    { name: 'GeForce NOW', services: [udp('video', '49003-49006', true)] },
    'presetHint.geforceNow',
    'nvidia gfn cloud gaming',
  ),
  preset(
    'Streaming',
    { name: 'Steam Remote Play', services: [udp('video', '27031-27036', true)] },
    'presetHint.steamRemotePlay',
    'steam link remote play together valve',
  ),
  guide('Streaming', 'Xbox Cloud Gaming', 'presetHint.xboxCloudGaming', 'xcloud xbox game pass'),
  preset(
    'Streaming',
    { name: 'PS Remote Play', services: [udp('video', '8572')] },
    'presetHint.psRemotePlay',
    'ps5 ps4 playstation portal sony',
  ),
  call('Cisco Webex', 'video', '9000', 'presetHint.ciscoWebex'),
  call('Mumble', 'voice', '64738', 'presetHint.mumble'),
  call('Slack huddles', 'video', '22466', 'presetHint.slackHuddles'),
  call('TeamSpeak', 'voice', '9987', 'presetHint.teamspeak'),
  call('Zoom Meetings', 'video', '8801-8810', 'presetHint.zoomMeetings'),
  guide('Calls & chat', 'Discord', 'presetHint.discord', 'voice chat video'),
  guide('Calls & chat', 'Microsoft Teams', 'presetHint.microsoftTeams', 'microsoft teams work meeting'),
  guide('Calls & chat', 'Google Meet', 'presetHint.googleMeet', 'hangouts google meet'),
  preset(
    'Transfers',
    { name: 'rsync', services: [{ priority: 'background', protocol: 'tcp', ports: '873', subnet: '', matchDscp: 0 }] },
    'presetHint.rsync',
    'backup file sync nas',
  ),
  preset(
    'Transfers',
    { name: 'Syncthing', services: [{ priority: 'background', protocol: 'any', ports: '22000', subnet: '', matchDscp: 0 }] },
    'presetHint.syncthing',
    'backup file sync quic tcp udp',
  ),
  guide('Transfers', 'Game downloads', 'presetHint.gameDownloads', 'steam epic xbox playstation ps5 updates downloads patches'),
];

export const builtIns = catalogue.flatMap((entry) => (entry.item ? [entry.item] : []));
// Identity matters. A previously saved preset can have a newly bundled name.
const descriptions = new Map(catalogue.flatMap((entry) => (entry.item ? [[entry.item, entry] as const] : [])));
export const descriptionFor = (item: AppPreset): Entry | undefined => descriptions.get(item);

export function entriesFor(personal: AppPreset[]): Entry[] {
  return [
    ...personal.map((item): Entry => ({ item, name: item.name, group: 'My presets', aliases: '', hint: '' })),
    ...catalogue,
  ];
}

const normalise = (s: string) =>
  s
    .normalize('NFKD')
    .replace(/\p{M}/gu, '')
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, ' ')
    .trim();
function covers(range: string | undefined, port: number): boolean {
  if (range === undefined || range === '') return false;
  const [first = 0, last = first] = range.split('-').map(Number);
  return port >= first && port <= last;
}

export function searchEntries(entries: Entry[], query: string): Entry[] {
  const terms = normalise(query).split(/\s+/).filter(Boolean);
  if (terms.length === 0) return entries;
  return entries.filter(({ name, group, aliases, item }) => {
    const services = item?.services ?? [];
    const text = normalise(
      [
        name,
        item?.name,
        group,
        categoryLabel(group),
        aliases,
        ...services.map((s) => [s.protocol, s.priority, s.subnet].join(' ')),
      ].join(' '),
    );
    return terms.every(
      (q) =>
        text.includes(q) ||
        (/^\d{1,5}$/.test(q) && services.some((s) => [s.sourcePorts, s.ports, s.ports6].some((p) => covers(p, Number(q))))),
    );
  });
}
