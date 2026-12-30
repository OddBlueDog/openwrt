# Italian (`it`): the translators' guide

Every `it` file follows this guide. Where it's silent, do what iOS, Android and
Windows do in Italian, then LuCI's `po/it/base.po`. Check a page's other texts
before choosing a new word, and use one word for one thing everywhere.

## Register and voice

- Address the reader as **tu**, as Apple and Google do: "Scegli il canale", "il tuo router", "puoi". Never Lei or voi, never "Si prega di".
- Buttons, menu actions and instructions: the **tu imperative**, short: Salva, Annulla, Chiudi, Riprova, Elimina, Attiva il Wi-Fi, Inserisci… Not infinitives ("Salvare").
- Progress texts: a noun + `…`: Salvataggio…, Caricamento…, Avvio…, Lettura dello stato…
- Status labels: an adjective agreeing with what it describes (Attivo / Attiva / Disattivato / Disattivata); with no clear noun, the masculine.
- Keep the English's short, friendly tone. Split a long sentence rather than stacking "il quale" or passives; "Quando salvi, …" rather than "Al salvataggio, …".

## Typography

- **Apostrophe: always ’ (U+2019)**: l’indirizzo, un’altra, dell’interfaccia, c’è. Never the ASCII `'`: in ICU it can start a quoted literal.
- No elision right before a placeholder: "di {name}", "la rete {ssid}", never "d’{name}" or "l’{name}".
- **Quotation marks: « »**, no spaces inside: «{query}». Quotes inside quotes: “ ”. Every English “ ” becomes « ».
- Accents: È (not E’), perché, né, più, già, può, sì.
- No space before `: ; ! ?`. Keep `…`, `·`, `–` (ranges: 1–32) and symbols as in English.
- A decimal typed in a text takes a comma: 2,4 GHz. Placeholders are formatted by the code. Percent sign without a space: 90%.
- **Sentence case everywhere** (titles, tabs, buttons, labels): "Impostazioni avanzate", "Reti vicine". Capitals only for the first word and names (Wi-Fi, Internet, MilkFlint, LuCI). Days, months and languages are lower case (lunedì, italiano).
- Page names inside a sentence keep the menu's spelling, without quotes: "nella pagina Registri", "in <link>Accesso al router</link>".

## Grammar

- Plurals: `one` and `other` only (leave CLDR's `many` out). `=0` and `=1` may stay.
- Loanwords take no plural `-s`: i router, i client, i feed, i backup, i frame, le password.
- Genders: il router, il Wi-Fi, il firewall, il DNS, il feed, il backup, il firmware, il frame, l’access point (m.), la VPN, la password, la radio (pl. le radio), la Smart Queue.
- **Internet** has a capital and usually no article: a Internet, da Internet, su Internet, la connessione a Internet.
- When a placeholder's gender or number is unknown, put a noun in front so the agreement follows the noun: "la banda {band}", "il dispositivo {name}", "la zona «{name}»".

## Glossary

| English                   | Italiano                                  | English                        | Italiano                                                          |
| ------------------------- | ----------------------------------------- | ------------------------------ | ----------------------------------------------------------------- |
| Wi-Fi                     | Wi-Fi (il Wi-Fi, la rete Wi-Fi)           | router                         | router                                                            |
| network                   | rete                                      | network name (SSID)            | nome della rete (SSID)                                            |
| password                  | password                                  | admin password                 | password di amministratore                                        |
| band                      | banda (la banda a 5 GHz)                  | channel                        | canale                                                            |
| channel width             | larghezza del canale                      | primary channel                | canale primario                                                   |
| radar channels (DFS)      | canali radar (DFS)                        | radar check                    | verifica radar                                                    |
| radar                     | radar                                     | radar scan                     | scansione radar                                                   |
| device                    | dispositivo                               | client                         | dispositivo; "client" only for software (client VPN, client DHCP) |
| access point              | access point                              | access point mode              | modalità access point                                             |
| guest network             | rete ospiti                               | home network                   | rete domestica                                                    |
| internet                  | Internet                                  | provider (ISP)                 | provider (il tuo provider); ISP stays                             |
| join / connect            | connettersi (a)                           | drop / disconnect              | disconnettersi                                                    |
| signal                    | segnale                                   | noise                          | rumore                                                            |
| interference              | interferenze                              | transmit power                 | potenza di trasmissione                                           |
| airtime                   | tempo di trasmissione                     | link (to a device)             | collegamento                                                      |
| country                   | paese                                     | security                       | sicurezza                                                         |
| encryption / cipher       | crittografia / cifratura                  | power save                     | risparmio energetico                                              |
| firewall                  | firewall                                  | rule                           | regola                                                            |
| zone                      | zona                                      | port                           | porta                                                             |
| port forward(s)           | inoltro di porta (inoltri)                | allow / block / silently block | Consenti / Blocca / Blocca in silenzio                            |
| blocklist / allowlist     | lista di blocco / lista consentiti        | list, feed (banIP)             | lista, feed                                                       |
| DNS server                | server DNS                                | VPN                            | VPN                                                               |
| latency                   | latenza                                   | bandwidth                      | larghezza di banda                                                |
| throughput, speed         | velocità                                  | speed test                     | test di velocità                                                  |
| download / upload (nouns) | download / upload                         | to download / to upload        | scaricare / caricare (a device sending: inviare)                  |
| bufferbloat               | bufferbloat (latenza sotto carico)        | Smart Queue                    | Smart Queue (a name)                                              |
| queue                     | coda                                      | shape / shaping                | limitare / limitazione del traffico                               |
| flow / packet             | flusso / pacchetto                        | frame                          | frame                                                             |
| flow offloading           | offloading dei flussi                     | packet steering                | packet steering                                                   |
| backup / back up          | backup / fare il backup                   | restore                        | ripristinare, ripristino                                          |
| factory reset             | ripristino delle impostazioni di fabbrica | firmware (image)               | (immagine del) firmware                                           |
| upgrade                   | aggiornamento, aggiornare                 | update (lists)                 | aggiornamento, aggiornare                                         |
| reboot / restart          | riavvio / riavviare (Riavvia)             | log                            | registro (i registri)                                             |
| settings                  | impostazioni                              | more settings                  | Altre impostazioni                                                |
| save / saving             | Salva / Salvataggio…                      | apply, Save & apply            | Applica, Salva e applica                                          |
| discard                   | Scarta                                    | cancel                         | Annulla                                                           |
| on, enabled / turn on     | attivo, attivato / attivare               | off, disabled / turn off       | disattivato / disattivare                                         |
| automatic, Auto           | Automatico (Automatica)                   | default                        | predefinito                                                       |
| custom                    | personalizzato                            | advanced                       | avanzate (Impostazioni avanzate)                                  |
| recommended               | consigliato                               | sign in / log out              | Accedi / Esci                                                     |
| uptime                    | tempo di attività                         | session                        | sessione                                                          |

Turn a feature or the Wi-Fi on and off with attivare / disattivare; accendere / spegnere only for power (the router, an LED).

Feature terms (other pages reuse them):

- **Firewall**: zones Internet, Rete domestica, Accesso remoto, VPN; input / output / forward = in entrata / in uscita / inoltro; policy = criterio; masquerading = mascheramento (masquerading); Don’t track = Non tracciare; a rule’s hits = riscontri; burst = raffica; DMZ stays.
- **Smart Queue**: tin = classe di priorità; Latency target = Obiettivo di latenza; Fair share per device = Equa ripartizione per dispositivo; Queue delay = Ritardo in coda; Dropped = Scartati; ECN-marked = Marcati ECN; Active flows = Flussi attivi; ACK filter = filtro ACK; Connection type = Tipo di connessione; overhead stays; multi-queue = multi-coda; Prioritise by traffic type = Priorità per tipo di traffico.
- **banIP**: presets Disattivato, Consigliato, Rigoroso, Personalizzato; Protection = Protezione; Updates = Aggiornamenti; Countries = Paesi; allowlist-only mode = modalità «solo lista consentiti»; hits = blocchi; nftables set / element / chain = set / elemento / catena; inbound / outbound = in entrata / in uscita; Auth-Key stays.
- **Wi-Fi**: Wi-Fi mode = Modalità Wi-Fi; legacy = obsoleto; beamforming, MU-MIMO, OFDMA, TWT stay; wake time = orario di risveglio; spatial reuse = riuso spaziale; link class = classe di collegamento; share of the air = quota del tempo di trasmissione; off limits (after radar) = non utilizzabile.

## Page and section names

| English            | Italiano                   | English            | Italiano                       | English         | Italiano            |
| ------------------ | -------------------------- | ------------------ | ------------------------------ | --------------- | ------------------- |
| Home               | Home                       | Internet           | Internet                       | DNS             | DNS                 |
| Operating mode     | Modalità operativa         | Networks & radios  | Reti e radio                   | Guest Wi-Fi     | Wi-Fi ospiti        |
| Nearby networks    | Reti vicine                | Radar scan         | Scansione radar                | All devices     | Tutti i dispositivi |
| Device control     | Controllo dispositivi      | LAN                | LAN                            | IPv6            | IPv6                |
| Remote access      | Accesso remoto             | Send through a VPN | Naviga tramite VPN             | Network quality | Qualità della rete  |
| Test bench         | Banco di prova             | Data usage         | Utilizzo dati                  | Smart Queue     | Smart Queue         |
| Performance tuning | Ottimizzazione prestazioni | Wi-Fi driver       | Driver Wi-Fi                   | Firewall        | Firewall            |
| Port forwards      | Inoltro porte              | AdGuard Home       | AdGuard Home                   | banIP           | banIP               |
| UPnP               | UPnP                       | About this router  | Info sul router                | Router access   | Accesso al router   |
| HTTPS              | HTTPS                      | Upgrade            | Aggiornamento firmware         | Name & time     | Nome e ora          |
| Scheduled tasks    | Attività pianificate       | Logs               | Registri                       | Backup & reset  | Backup e ripristino |
| Themes             | Temi                       | Language           | Lingua                         | Diagnostics     | Diagnostica         |
| System log         | Registro di sistema        | Kernel log         | Registro del kernel            | Wi-Fi log       | Registro Wi-Fi      |
| Radar log          | Registro radar             | Debug log          | Registro di debug              | DNS log         | Registro DNS        |
| banIP log          | Registro banIP             | Crash reports      | Rapporti sugli arresti anomali | Your lists      | Le tue liste        |
| Activity           | Attività                   | Zones              | Zone                           | Rules           | Regole              |

Menu groups: Dispositivi, Wi-Fi, Velocità e latenza, Rete, Sicurezza, VPN, Sistema, Avanzate.
