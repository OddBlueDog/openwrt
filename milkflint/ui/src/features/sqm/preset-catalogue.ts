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
interface Description {
  group: Category;
  name: string;
  aliases: string;
  hint: string;
}
export type Entry = Description & ({ item: AppPreset } | { item?: undefined });

function preset(group: Group, item: AppPreset, hint: string, aliases = ''): Entry {
  return { group, item, name: item.name, aliases, hint };
}
function guide(group: Group, name: string, hint: string, aliases = ''): Entry {
  return { group, name, hint, aliases };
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
const game = (name: string, ports: string[], hint: string, aliases = '') =>
  preset('Games', { name, services: ports.map((p) => udp('gaming', p)) }, hint, aliases);
const call = (name: string, priority: 'voice' | 'video', ports: string, hint: string) =>
  preset('Calls & chat', { name, services: [udp(priority, ports)] }, hint);

// NAT troubleshooting lists often include login, patching and extremely
// wide ranges. Where those are the only clues, take the user to a live
// sample instead. Never turn a guide into an empty or all-UDP service.
export const catalogue: Entry[] = [
  preset(
    'Consoles',
    { name: 'Xbox Live', services: [udp('gaming', '3074', true)] },
    'Xbox One and Series X|S can use a different local port. Check the client port during play.',
    'xbox network xbox series x s one multiplayer game pass',
  ),
  preset(
    'Consoles',
    { name: 'PlayStation Network', services: [udp('gaming', '3478-3479')] },
    'PS5 and PS4 network services. These shared ports can carry session setup or chat. Games may use other ports.',
    'playstation 5 playstation 4 psn ps5 ps4 sony',
  ),
  guide(
    'Consoles',
    'Nintendo Switch Online',
    'Choose your Switch or Switch 2. Compare the lobby with an online race or match. Ports can vary by game and peer.',
    'nintendo online nso mario kart 8 deluxe world splatoon 3 super smash bros ultimate pokemon animal crossing switch 2',
  ),
  game(
    'ARK',
    ['7777'],
    'Dedicated servers using the default game port. Check the server address for a custom port.',
    'survival evolved ascended',
  ),
  game(
    'Call of Duty',
    ['3074'],
    'Warzone and Black Ops 6 or 7 on PC, PlayStation and Xbox. Only the shared UDP port is included. Check which end uses it.',
    'cod warzone bo6 bo7 mwii mwiii modern warfare 2 3 xbox ps5 ps4 pc steam',
  ),
  game(
    'Counter-Strike 2',
    ['27015'],
    'Community servers on the usual Steam game port. Matchmaking relays and other games can use different ports.',
    'counter strike cs2 csgo steam source valve',
  ),
  game(
    'Destiny 2',
    ['27015-27200'],
    'A shared destination range for PC, Xbox and PlayStation. Other Steam games can match too.',
    'bungie d2 steam xbox ps5 ps4',
  ),
  game('Factorio', ['34197'], 'Direct connections to servers using the default port. Check for a custom port.'),
  game(
    'GTA Online & Red Dead Online',
    ['6672', '61455-61458'],
    'Rockstar lists these ports for both PC games. Check the server port during a session.',
    'grand theft auto v gta 5 red dead redemption 2 rdr2 rockstar pc',
  ),
  game('Hytale', ['5520'], 'Dedicated servers on the default port. A host can change it.'),
  preset(
    'Games',
    league,
    'Two Riot client ranges. One overlaps VALORANT and Rocket League. Check the destination while playing.',
    'lol riot league of legends pc',
  ),
  preset(
    'Games',
    bedrock,
    'Default Bedrock server ports. Java Edition uses a different protocol.',
    'minecraft bedrock edition xbox ps5 switch',
  ),
  game('Palworld', ['8211'], 'Dedicated servers using the default game port. A host can change it.'),
  game('Project Zomboid', ['16262'], 'Default direct connection only. Steam queries and relays are excluded.', 'pz'),
  game(
    'Rocket League',
    ['7000-9000'],
    'PC, Xbox and PlayStation. This wide range overlaps Riot games and some call apps. Use the Switch guide for Nintendo.',
    'rl epic steam pc xbox ps5 ps4',
  ),
  game('Rust', ['28015'], 'Dedicated servers using the standard game port. Check custom servers individually.', 'facepunch'),
  game(
    'Steam game traffic',
    ['27000-27250'],
    'Valve’s shared game range. Other Steam games and some content traffic can match too.',
    'valve steam deck pc dota 2 team fortress 2 tf2 cs2',
  ),
  game('Valheim', ['2456-2457'], 'Steam dedicated servers on the default ports. Crossplay relays may differ.', 'steam'),
  game(
    'VALORANT',
    ['7000-8000', '8180-8181'],
    'Riot client ranges shared with other games. Check for overlap with League of Legends and Rocket League.',
    'riot valorant pc',
  ),
  preset(
    'Games',
    { name: 'Warframe', services: ['4950', '4955'].map((p) => udp('gaming', p, true)) },
    'For the 4950 and 4955 pair in the game’s Network Ports setting. Other pairs need a custom match.',
    'digital extremes',
  ),
  game(
    'World of Tanks',
    ['32800-32900'],
    'One published game range. Other ports and games from Wargaming can overlap.',
    'wot wargaming',
  ),
  game(
    'World of Warships',
    ['20013-20014', '20018', '20020', '32800-32816'],
    'PC game ports. Some overlap World of Tanks. Review all four rules before saving.',
    'wows wargaming',
  ),
  guide('Games', 'Apex Legends', 'Compare the lobby with a live match on the same device.', 'ea apex'),
  guide(
    'Games',
    'EA Sports FC',
    'Start an online match after taking a sample in the menus.',
    'fifa eafc fc 25 26 27 ultimate team clubs',
  ),
  guide(
    'Games',
    'Fortnite',
    'Compare the lobby with a match. The published port list also covers the Epic launcher.',
    'epic games battle royale',
  ),
  guide('Games', 'Overwatch 2', 'Join a match with voice chat off to isolate gameplay.', 'ow2 blizzard battle net'),
  guide(
    'Games',
    'Rainbow Six Siege',
    'Compare the main menu with a round on your current server.',
    'r6 siege x ubisoft tom clancy',
  ),
  guide('Games', 'Roblox', 'Join one experience and compare. The published range is shared with many apps.', 'roblox'),
  guide('Games', 'Marvel Rivals', 'Compare the menu with a live round. Repeat if the server changes.'),
  guide('Games', 'Battlefield 6', 'Compare before and after joining a server. Repeat for a different server.', 'bf6 ea redsec'),
  guide(
    'Games',
    'iRacing',
    'Compare while joining a race. The server range is too broad to give every port Gaming priority.',
    'sim racing',
  ),
  preset(
    'Streaming',
    { name: 'GeForce NOW', services: [udp('video', '49003-49006', true)] },
    'Native app UDP streaming ports. Browser sessions and TCP input are excluded. Use Video for sustained streams.',
    'nvidia gfn cloud gaming',
  ),
  preset(
    'Streaming',
    { name: 'Steam Remote Play', services: [udp('video', '27031-27036', true)] },
    'Steam’s local UDP ports for streaming over the internet. Same-network play stays outside Smart Queue.',
    'steam link remote play together valve',
  ),
  guide(
    'Streaming',
    'Xbox Cloud Gaming',
    'Start a cloud session after taking the first reading. Video suits a sustained stream.',
    'xcloud xbox game pass',
  ),
  preset(
    'Streaming',
    { name: 'PS Remote Play', services: [udp('video', '8572')] },
    'For a connection to a remote console. The stream can use other ports. Local play stays outside Smart Queue.',
    'ps5 ps4 playstation portal sony',
  ),
  call('Cisco Webex', 'video', '9000', 'Primary Webex Meetings media. Audio and video share this port.'),
  call('Mumble', 'voice', '64738', 'Default voice server port. Custom servers and TCP fallback may differ.'),
  call('Slack huddles', 'video', '22466', 'Covers one media port. Shared relay and web fallback ports are excluded.'),
  call('TeamSpeak', 'voice', '9987', 'Default TeamSpeak 3 voice server port. Check custom servers individually.'),
  call('Zoom Meetings', 'video', '8801-8810', 'This range can match other apps. Automatic priorities also check Zoom addresses.'),
  guide(
    'Calls & chat',
    'Discord',
    'Join a voice channel, then compare. Start screen sharing separately to isolate it.',
    'voice chat video',
  ),
  guide(
    'Calls & chat',
    'Microsoft Teams',
    'Automatic priorities already check Teams endpoints. Compare during a call for a device-specific rule.',
    'microsoft teams work meeting',
  ),
  guide(
    'Calls & chat',
    'Google Meet',
    'Join a meeting and compare the media connections. Avoid prioritising all encrypted web traffic.',
    'hangouts google meet',
  ),
  preset(
    'Transfers',
    { name: 'rsync', services: [{ priority: 'background', protocol: 'tcp', ports: '873', subnet: '', matchDscp: 0 }] },
    'Backups to a remote rsync daemon. Transfers over SSH use a different service.',
    'backup file sync nas',
  ),
  preset(
    'Transfers',
    { name: 'Syncthing', services: [{ priority: 'background', protocol: 'any', ports: '22000', subnet: '', matchDscp: 0 }] },
    'Direct TCP and QUIC file sync on the default port. Relay and local traffic can differ.',
    'backup file sync quic tcp udp',
  ),
  guide(
    'Transfers',
    'Game downloads',
    'Pause and resume one download. Choose Background for its server to let interactive traffic go first.',
    'steam epic xbox playstation ps5 updates downloads patches',
  ),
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
      [name, group, aliases, ...services.map((s) => [s.protocol, s.priority, s.subnet].join(' '))].join(' '),
    );
    return terms.every(
      (q) =>
        text.includes(q) ||
        (/^\d{1,5}$/.test(q) && services.some((s) => [s.sourcePorts, s.ports, s.ports6].some((p) => covers(p, Number(q))))),
    );
  });
}
