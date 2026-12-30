# German (`de`): the translators' guide

Read this before translating a namespace. Same word for the same thing, everywhere.

## Register and tone

- **Sie**, always (as AVM, TP-Link and Telekom do): „Wählen Sie …“, „Ihr Router“. Sie/Ihr/Ihnen capitalised. Never du.
- **Buttons and actions**: infinitive, verb last: „Speichern“, „WLAN ausschalten“, „Erneut versuchen“. A confirm dialog's title is the action as a question: „WLAN ausschalten?“
- **Instructions in sentences**: imperative with Sie („Speichern Sie zuerst.“), or impersonal when shorter („Zum Speichern die markierten Felder korrigieren.“). No „Bitte“ except in errors that ask for something.
- **Headings and labels**: short noun phrases („Kanalbreite“, „Radarerkennung“). A heading stays a heading.
- **Status / in-progress**: „Wird gespeichert…“, „Wird gelesen…“, „Startet…“. Errors: impersonal passive: „Die Einstellungen konnten nicht geladen werden.“
- Plain and friendly like the English; don't translate word for word, don't add officialese. Keep labels compact: the menu and buttons have little room. Prefer a shorter natural word over a literal long one.

## Typography

- Quotes „…“ (U+201E, U+201C); inner quotes ‚…‘. English “…” becomes „…“.
- Apostrophe ’ (U+2019), rarely needed: genitive of names has none (Sams iPad).
- Ellipsis `…` (one character), straight after the word: „Wird geladen…“.
- Dash: spaced en dash „ – “ for asides; ranges unspaced: 8–63, 1–32 Zeichen. Keep `·` separators.
- Space between number and unit: 5 GHz, 20 MHz, 90 %, 2 s. Decimal comma in literal text: 2,4 GHz (placeholders are formatted by the code: leave `{x, number}` alone).
- Capitals: normal German rules only (nouns capitalised), in headings too. No English Title Case.
- Compounds with a name, abbreviation or English word take hyphens: WLAN-Passwort, DNS-Server, IPv6-Adresse, banIP-Protokoll, CAKE-Optionen, WireGuard-Server, 5-GHz-Netzwerk, Smart-Queue-Einstellungen.
- Plural forms: `one` and `other` (`=0`/`=1` may stay as extras). `#` goes where the number goes: „{n, plural, one {# Gerät} other {# Geräte}}“.

## Glossary

| English                       | Deutsch                                           | English               | Deutsch                                |
| ----------------------------- | ------------------------------------------------- | --------------------- | -------------------------------------- |
| Wi-Fi                         | WLAN (das)                                        | Wi-Fi 6 / 802.11ax    | Wi-Fi 6 / 802.11ax (unchanged)         |
| Wi-Fi network                 | WLAN, WLAN-Netzwerk                               | router                | Router (der)                           |
| network                       | Netzwerk (pl. Netzwerke)                          | home network          | Heimnetz                               |
| network name (SSID)           | Netzwerkname (SSID)                               | password              | Passwort (not Kennwort)                |
| admin password                | Admin-Passwort                                    | band                  | Band (das, pl. Bänder): 5-GHz-Band     |
| channel                       | Kanal (pl. Kanäle)                                | channel width         | Kanalbreite                            |
| primary channel               | Hauptkanal                                        | radio (the hardware)  | Funkmodul                              |
| transmit power                | Sendeleistung                                     | country               | Land                                   |
| device                        | Gerät                                             | client / station      | Gerät (Client only if technical)       |
| access point                  | Access Point (der)                                | access point mode     | Access-Point-Modus                     |
| guest network                 | Gastnetz                                          | Guest Wi-Fi           | Gast-WLAN                              |
| internet                      | Internet (das)                                    | provider (ISP)        | Internetanbieter, Anbieter             |
| line (the connection's speed) | Anschluss                                         | connection            | Verbindung                             |
| firewall                      | Firewall (die)                                    | port forward(ing)     | Portfreigabe (pl. Portfreigaben)       |
| rule                          | Regel                                             | zone                  | Zone                                   |
| allow / block                 | zulassen / sperren                                | allowlist / blocklist | Zulassungsliste / Sperrliste           |
| DNS, DNS server               | DNS, DNS-Server                                   | VPN                   | VPN (das)                              |
| latency                       | Latenz                                            | bandwidth             | Bandbreite                             |
| throughput                    | Durchsatz                                         | speed                 | Geschwindigkeit (short: Tempo)         |
| upload / download (noun)      | Upload / Download (der)                           | to upload / download  | hochladen / herunterladen              |
| bufferbloat                   | Bufferbloat                                       | Smart Queue           | Smart Queue (a name; avoid an article) |
| queue                         | Warteschlange                                     | shaping / to shape    | Shaping / begrenzen                    |
| signal (strength)             | Signal(stärke)                                    | interference          | Störungen                              |
| noise                         | Rauschen                                          | airtime               | Sendezeit (Airtime-Fairness as a name) |
| radar                         | Radar (das)                                       | radar check (CAC)     | Radarprüfung                           |
| radar scan                    | Radar-Scan                                        | radar channels        | Radarkanäle (DFS stays)                |
| offloading                    | Offloading (Flow-Offloading, Hardware-Offloading) | packet steering       | Packet Steering                        |
| backup / to back up           | Sicherung / sichern                               | restore               | wiederherstellen                       |
| upgrade (noun / verb)         | Firmware-Update / aktualisieren                   | firmware (image)      | Firmware(-Image)                       |
| reboot / restart              | Neustart / neu starten                            | log, logs             | Protokoll, Protokolle                  |
| settings                      | Einstellungen                                     | More settings         | Weitere Einstellungen                  |
| Advanced                      | Erweitert                                         | Save                  | Speichern                              |
| Apply / Save & apply          | Übernehmen / Speichern & übernehmen               | Discard / revert      | Verwerfen                              |
| Cancel / Close                | Abbrechen / Schließen                             | Try again / Reload    | Erneut versuchen / Neu laden           |
| on / enabled                  | Ein / aktiviert                                   | off / disabled        | Aus / deaktiviert                      |
| turn on / off                 | einschalten / ausschalten                         | Automatic / Auto      | Automatisch / Auto                     |
| Sign in / Log out             | Anmelden / Abmelden                               | session               | Sitzung                                |
| schedule                      | Zeitplan                                          | time zone             | Zeitzone                               |
| page / tab                    | Seite / Tab                                       | theme                 | Design                                 |
| speed test                    | Speedtest                                         | IP / MAC address      | IP-Adresse / MAC-Adresse               |

## Page names (menu.json `page.*.title`): use exactly these

Übersicht (Home) · Internet · DNS · Betriebsmodus (Operating mode) · Netzwerke & Funk (Networks & radios) · Gast-WLAN · Netzwerke in der Nähe (Nearby networks) · Radar-Scan · Alle Geräte · Internetzeiten (Device control) · LAN · IPv6 · Fernzugriff (Remote access) · Über ein VPN leiten (Send through a VPN) · Verbindungsqualität (Network quality) · Teststand (Test bench) · Datennutzung (Data usage) · Smart Queue · Feintuning (Performance tuning) · WLAN-Treiber · Firewall · Portfreigaben (Port forwards) · AdGuard Home · banIP · UPnP · Über diesen Router (About this router) · Routerzugang (Router access) · HTTPS · Firmware-Update (Upgrade) · Name & Zeit · Geplante Aufgaben · Protokolle (Logs) · Sichern & Zurücksetzen (Backup & reset) · Designs (Themes) · Sprache.

Menu groups: Geräte · WLAN · Tempo & Latenz · Netzwerk · Sicherheit · VPN · System · Erweitert.

Where a text names a page (a link such as „<link>Operating Mode</link>“), use the page name above. The Home page is „Übersicht“ in running text too („auf der Übersicht“).

## Settled while translating (follow these too)

- After a colon, a full sentence starts with a capital („…: Dann erreicht …“); a fragment stays lower case.
- Errors that state a limit: „Erlaubt sind 1 bis 32 Zeichen.“ Examples: „z. B.“ X's default: „Standard von X“ („Standard von OpenWrt“, „Standardmäßig 20 s.“).
- Join a network: „sich verbinden“ (reconnect by itself: „verbinden sich von selbst wieder“). Cipher: „Verschlüsselungsverfahren“. Link (a device's radio link): „Verbindung“.
- Smart Queue takes neuter adjectives when unavoidable („bei ausgeschaltetem Smart Queue“, „sobald es läuft“).
- CAKE tins: „Klassen“ (Hintergrund, Normal, Video, Sprache); flow: „Datenstrom“; drop (verb): „verwerfen“.
- banIP and list updates: „Update“ (das), verb „aktualisieren“; a feed in plain text is a „Liste“, „Feed“ only for banIP's own term („Eigene Feeds“); Protection / Activity tabs: „Schutz“ / „Aktivität“.
- Firewall: Allow / Block / Silently block = „Zulassen“ / „Sperren“ / „Still sperren“; input / output / forward = „Eingehend“ / „Ausgehend“ / „Weiterleitung“; zone titles Internet, Heimnetz, Fernzugriff, VPN.
- Firewall's `zone.phrase.*` (used by port-forwards too) are singular nominative phrases with article: „das Internet“, „Ihr Heimnetz“, „der Router“, „jedes Gerät im Fernzugriff“. Put `{from}`/`{zone}` where a nominative fits (subject, or after a colon).
- A page named in a sentence: „auf der Seite Protokolle“, „unter Erweitert“; a quoted option or button: „Weitere Einstellungen“ in „…“.

## Leave as they are

Product names (MilkFlint, OpenWrt, LuCI, WireGuard, AdGuard Home, banIP, CAKE, SQM), protocol and standard names (DHCP, NAT, WPA3, DFS, TWT, OFDMA, MU-MIMO, ECN, DSCP…), interface names, commands, UCI options, anything in `<code>`. „Wi-Fi 5/6“ stay as generation names; plain „Wi-Fi“ is „WLAN“.
