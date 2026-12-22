// Other words people use for what each page does, so the menu's search finds
// "QoS" on Smart Queue and "SSID" on Networks & radios. Lower case. Pages out
// of the menu aren't searched: their words go on the tab or card they became
// (sections.ts).
import type { FeatureId } from './ids';

export const keywords: Partial<Readonly<Record<FeatureId, string>>> = {
  dashboard: 'overview status dashboard home',
  'multi-wan': 'backup failover second internet wan mwan3 multiwan link health load balancing routing policies',
  internet: 'wan pppoe dhcp vlan provider isp connection',
  dns: 'resolver nameserver doh dot quad9 cloudflare pi-hole encrypted',
  ddns: 'dynamic dns duckdns desec dedyn dynu cloudflare hostname domain remote ip update',
  mode: 'access point ap bridge router mode',
  interfaces: 'interface netifd device port bridge vlan mac address clone mtu jumbo restart stop start ifup ifdown',
  'static-routes': 'route route6 routing gateway next hop metric table subnet network',
  storage:
    'usb drive disk stick hard drive storage mount exfat ntfs fat32 ext4 eject safely remove file sharing share samba smb nas network drive windows mac folder media server dlna upnp tv minidlna',
  diagnostics: 'ping ping6 icmp reachability troubleshoot network test',
  wifi: 'wireless ssid password network name channel band 2.4 5 ghz radio country transmit power dfs',
  'wifi-guest': 'guest visitors smart home iot qr isolation',
  'wifi-roaming': 'roaming handoff fast transition 802.11r 802.11k 802.11v usteer mobility domain steering ap',
  mesh: 'mesh 802.11s mesh11sd backhaul wireless nodes satellite peer portal',
  'wifi-scan': 'scan neighbours nearby interference channel survey radar dfs weather',
  clients: 'devices dhcp leases reserve block rename hostname mac ipv6 duid wired wifi speed limit throttle bandwidth cap',
  'device-control': 'parental controls kids children family bedtime schedule pause internet block screen time safesearch youtube',
  lan: 'lan access point management ip relay reservations import dhcp range subnet router address ip leases dhcpv6 duid connections conntrack',
  subnets:
    'subnet subnets vlan vlans gateway netmask dhcp range lan network 802.1q tagged untagged trunk access port pvid native iot cameras smart home work switch managed access point bridge vlan filtering isolate segment',
  ipv6: 'ipv6 slaac dhcpv6 prefix delegation ula',
  'remote-access': 'wireguard openvpn vpn server phone laptop away from home tunnelblick ovpn certificate',
  'vpn-client': 'wireguard vpn client provider privacy',
  tailscale:
    'tailnet mesh vpn headscale wireguard magicdns subnet router exit node remote access away from home site to site ssh cgnat',
  'network-quality': 'ping jitter loss latency monitor quality',
  'test-bench': 'test speed devices together benchmark',
  'data-statistics': 'bandwidth usage traffic data totals nlbwmon',
  sqm: 'qos sqm cake bufferbloat shaping latency speed limit diffserv4 queue',
  priorities:
    'traffic priorities dscp qos wmm prioritisation prioritization prioritise prioritize gaming games calls voip video p2p torrents background presets find traffic connections',
  tuning: 'performance rss rps gro offload steering irq cores',
  firewall: 'rules ports zones nat block forward allow drop reject',
  adguardhome: 'ads adblock filtering dns blocklist trackers',
  dnsfilter: 'dns filter ads adblock blocklist trackers malware phishing parental',
  banip: 'blocklist ban ip country asn threats',
  upnp: 'upnp nat-pmp ports games console',
  'port-forwards': 'port forward nat dmz open ports games console camera server',
  'wifi-driver':
    'airtime fairness twt target wake time spatial reuse bss colour mu edca mu-mimo mimo ofdma muru downlink uplink multicast dscp qos map beamforming driver',
  'system-overview': 'hardware model firmware memory storage about',
  'admin-password':
    'root login password ssh luci https certificate tls ssl router access dropbear keys authorized_keys ed25519 ecdsa p-384 p-521 apk repository package keys',
  upgrade: 'firmware update sysupgrade flash image',
  packages: 'software apk install reinstall restore upgrade retry packages luci',
  time: 'hostname name time zone ntp clock',
  schedules: 'cron crontab reboot restart schedule wifi off command job timer',
  startup: 'init initscripts init.d services daemons boot rc.local local startup start stop restart enable disable',
  processes: 'top ps pid cpu memory ram threads kill signal terminate hangup sighup sigterm sigkill daemon running',
  themes:
    'theme appearance look colour color colours colors palette dark light mode honey plain custom accent contrast okabe ito blind blindness colourblind colorblind import export share file',
  logs: 'syslog kernel log crash kfence debug',
  'backup-reset': 'backup restore factory reset restart reboot',
};
