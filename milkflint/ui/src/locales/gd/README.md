# Scottish Gaelic (gd) translation guide

Sources: Microsoft's Scottish Gaelic Style Guide and Terminology Collection, Akerbeltz's GNOME/Firefox
localisations (GunChleoc, Michael Bauer), Am Faclair Beag. LuCI has no Gaelic. These decisions are final.

## Register and voice

- Address the user as **thu**, never sibh: both Microsoft's guide and Akerbeltz's software use thu
  ("sibh is too formal in the context of computing"). So: `Sàbhail`, `bu chòir dhut`, `a bheil thu airson…?`,
  `an lìonra agad`. No calque of "please" (no `mas e do thoil e`): a plain imperative is polite enough.
- Buttons and actions: singular imperative (`Sàbhail`, `Sguir dheth`, `Feuch ris a-rithist`, `Cuir ris`).
  Headings and page titles: nouns or noun phrases (`Roghainnean`, `Lìonraidhean is rèidiothan`).
- In progress (`Saving…`): `A’ sàbhaladh…`, `’Ga chur an sàs…`. Done/failed: verb in full
  (`Chaidh a shàbhaladh.`, `Cha b’ urrainn dhuinn na roghainnean a luchdadh`). Use `cha ghabh … a` for "can't".
- The router speaks as "it" (`Tha an rùtar…`); inanimate things are referred to with **e**.
- Tone: friendly, short, everyday Gaelic; no dialect forms (`ceàrn` not `ceàrnaidh`); `dhan`, `dhen`.

## Typography

- Quotes: ‘ ’ wherever the English has “ ” (`‘{query}’`); “ ” only for a quote inside a quote.
- Apostrophe: always ’ (U+2019): `a’`, `’s`, `dh’`, `’ga`, `b’ urrainn`. Never type an ASCII `'` (it is ICU's quote
  character). Write `’S e`, `B’ e`; don't elide vowels (`a tha`, not `a th’`).
- Sentence case everywhere (titles, buttons, menu): only the first word and names get a capital.
  `t- h- n-` are never capitalised: `Na h-uidheaman uile`, `An t-eadar-lìon`.
- `&` in titles and labels → `is` (`Ainm is àm`); in sentences "and" → `agus` or `is`. No `⁊` (fonts lack it).
- Hyphenated adverbs: `a-nis`, `an-dràsta`, `an-seo`, `a-steach`, `a-mach`, `a-rithist`, `an-còmhnaidh`, `a-nuas`.
- Punctuation and spacing as in British English: no space before `: ; ! ?`; keep `…`, `·`, emoji, symbols.
- Spelling: GOC 2009 as Microsoft applies it, so no grave before ll/nn/rr/m: `cearr`, `nas fhearr`, `cunntas`.
- Words for counts that a `{x}` placeholder (not `#`) gives: rephrase as `Liostaichean: {done} à {total}` so no noun
  follows the number. "X of Y" is `{x} à {y}`.

## Names, placeholders, lenition

- Never inflect or lenite a product name or placeholder: `le banIP`, `do MilkFlint`. Keep placeholders out of
  leniting spots; put a noun before them (`air an lìonra {name}`) or use a colon (`Cha deach a shàbhaladh: {error}`).
- Keep protocol names and the technical names in the brief as they are (DNS, SSID, Wi-Fi 6, 802.11ax, CAKE…).
  `bufferbloat` stays English (explain in Gaelic where the text explains it).

## Plurals: one (1, 11) · two (2, 12) · few (3–10, 13–19) · other (0, 20+, others)

Gaelic counts with the singular except 3–19, which take the plural. Write each form as it reads with the digit:

- one: singular, lenited as after `aon` (not d t s): `# mhionaid`, `# phort`, `# uidheam`
- two: singular, lenited as after `dà` (all lenitable letters): `# mhionaid`, `# dhiog`, `# sheòladh`
- few: plural, no lenition: `# mionaidean`, `# diogan`, `# seòlaidhean`
- other: singular, no lenition: `# mionaid`, `# diog`, `# seòladh`
  Common nouns: mionaid (minutes) · diog (seconds) · uair a thìde/uairean a thìde · latha/làithean ·
  uidheam/uidheaman · lìonra/lìonraidhean · seòladh/seòlaidhean · port/puirt · riaghailt/riaghailtean ·
  pacaid/pacaidean · liosta/liostaichean · inntrigeadh/inntrigidhean · rud/rudan. After `dà`, an adjective is
  singular and lenited (`2 lìonra ùr`); better, leave adjectives out of plural messages. `=0`/`=1` may be kept.
  `one` also covers 11, so never write a number-less text there: put "a minute" in `=1 {mu mhionaid}` and keep
  `one {mu # mhionaid}`. Ex.: `=1 {mu mhionaid} one {mu # mhionaid} two {mu # mhionaid} few {mu # mionaidean} other {mu # mionaid}`.

## Glossary

| English                           | Gaelic                                                                                                        | English               | Gaelic                                      |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------- | --------------------- | ------------------------------------------- |
| Wi-Fi                             | WiFi (Wi-Fi 6/7 stay)                                                                                         | router                | rùtar m. (gen. rùtair, pl. rùtaran)         |
| network                           | lìonra m. (gen. lìonraidh)                                                                                    | network name (SSID)   | ainm an lìonraidh                           |
| password                          | facal-faire m. (pl. faclan-faire)                                                                             | admin password        | facal-faire an rianaire                     |
| band                              | bann m. (`am bann 5 GHz`)                                                                                     | channel               | seanail f. (`an t-seanail`, pl. seanailean) |
| channel width                     | leud na seanail                                                                                               | radio                 | rèidio m. (pl. rèidiothan)                  |
| device                            | uidheam m. (pl. uidheaman)                                                                                    | client                | cliant m. (technical only; else uidheam)    |
| access point                      | puing-inntrigidh f.                                                                                           | guest network         | lìonra nan aoighean                         |
| internet                          | an t-eadar-lìon (gen. an eadar-lìn)                                                                           | provider (ISP)        | solaraiche m. (an eadar-lìn)                |
| firewall                          | cachaileith-theine f. (a’ chachaileith-theine)                                                                | port                  | port m. (gen./pl. puirt)                    |
| port forwarding                   | ath-stiùireadh puirt (pl. ath-stiùiridhean puirt)                                                             | rule                  | riaghailt f.                                |
| zone                              | sòn m. (pl. sònaichean)                                                                                       | DNS / DNS server      | DNS / frithealaiche DNS                     |
| VPN                               | VPN                                                                                                           | server                | frithealaiche m.                            |
| latency                           | dàil f. (gen. dàlach)                                                                                         | bandwidth             | leud-banna m.                               |
| throughput                        | tro-chur m.                                                                                                   | speed                 | luaths m.                                   |
| upload                            | luchdadh suas; v. luchdaich suas                                                                              | download              | luchdadh a-nuas; v. luchdaich a-nuas        |
| bufferbloat                       | bufferbloat                                                                                                   | Smart Queue           | Ciutha glic                                 |
| queue                             | ciutha m. (pl. ciuthan)                                                                                       | signal / strength     | siognail m. / neart an t-siognail           |
| interference                      | eadraiginn f.                                                                                                 | radar                 | rèidear m.                                  |
| scan                              | sgana m.; v. dèan sgana                                                                                       | traffic / packet      | trafaig f. / pacaid f.                      |
| backup                            | lethbhreac-glèidhidh m.                                                                                       | back up               | dèan lethbhreac-glèidhidh                   |
| restore                           | aisig; n. aiseag                                                                                              | reset / factory reset | ath-shuidhich / roghainnean an fhactaraidh  |
| upgrade                           | àrdaich; n. àrdachadh                                                                                         | firmware / image      | bathar-an-sàs m. / ìomhaigh f.              |
| restart, reboot                   | ath-thòisich; n. ath-thòiseachadh                                                                             | log                   | loga m. (pl. logaichean)                    |
| settings / setting                | roghainnean / roghainn f.                                                                                     | save                  | Sàbhail                                     |
| apply                             | Cuir an sàs                                                                                                   | discard               | Tilg air falbh                              |
| cancel                            | Sguir dheth                                                                                                   | close                 | Dùin                                        |
| on / off (state)                  | Air / Dheth                                                                                                   | turn on / off         | cuir air / cuir dheth                       |
| enabled / disabled                | an comas / à comas                                                                                            | enable / disable      | cuir an comas / cuir à comas                |
| automatic                         | fèin-obrachail                                                                                                | default               | bun-roghainn f.                             |
| connection / connect              | ceangal m. / ceangail ri                                                                                      | disconnect            | dì-cheangail                                |
| address                           | seòladh m.                                                                                                    | gateway               | bealach m.                                  |
| block / allow                     | bac / ceadaich                                                                                                | blocklist / allowlist | liosta-bhacaidh / liosta-cheadachaidh f.    |
| security                          | tèarainteachd f.                                                                                              | encrypted             | crioptaichte                                |
| certificate                       | teisteanas m.                                                                                                 | country               | dùthaich f.                                 |
| sign in / out                     | clàraich a-steach / a-mach                                                                                    | kernel / driver       | eitean m. / dràibhear m.                    |
| schedule                          | sgeideal m.                                                                                                   | error                 | mearachd f.                                 |
| cipher                            | dòigh crioptachaidh f.                                                                                        | QR code               | còd QR m.                                   |
| feed (banIP list source)          | inbhir m. (pl. inbhirean)                                                                                     | hostname              | ainm an òstair                              |
| lease (DHCP)                      | gabhail f. (`gabhail DHCP`)                                                                                   | subnet / prefix       | fo-lìon m. / ro-leasachan m.                |
| filter                            | criathrag f.; v. criathraich                                                                                  | source / destination  | tùs m. / ceann-uidhe m.                     |
| protocol                          | pròtacal m.                                                                                                   | attack / threat       | ionnsaigh f. / bagairt f.                   |
| accept / reject / drop (firewall) | gabh ris / diùlt / tilg air falbh                                                                             | incoming / outgoing   | a-steach / a-mach                           |
| transmit power                    | cumhachd tar-chuir f.                                                                                         | noise (radio)         | fuaim m.                                    |
| airtime                           | ùine-adhair f.                                                                                                | primary (channel)     | prìomh (`prìomh sheanail`)                  |
| allowed / blocked                 | ceadaichte / bacte                                                                                            | standard (802.11)     | stannard m.                                 |
| shaping (traffic)                 | cumadh m.; "shape X" = dèan cumadh air X; shaped = fo chumadh (never the verb `cum`: it reads as `cùm`, keep) | line (ISP)            | loidhne f.                                  |
| flow                              | sruth m. (pl. sruthan)                                                                                        | frame                 | frèam m. (pl. frèaman)                      |
| share (of air/bandwidth)          | cuibhreann m.                                                                                                 | priority              | prìomhachas m.                              |
| byte                              | baidht m. (`# bhaidht`, `# baidhtean`)                                                                        | request               | iarrtas m. (pl. iarrtasan)                  |
| flow offloading                   | aithghearrachd shruthan f. (sa bhathar-bhog / sa bhathar-chruaidh)                                            | forwarding (zones)    | cur air adhart m.                           |
| tin (CAKE)                        | roinn f. (pl. roinnean)                                                                                       | host                  | òstair m. (pl. òstairean)                   |
| chain (firewall)                  | sreath f. (pl. sreathan)                                                                                      | sender                | neach-cuir m. (never seòladair, "sailor")   |

## Page names (menu.json)

Home **Dachaigh** · Internet **Eadar-lìon** · DNS **DNS** · Operating mode **Modh obrachaidh** · Networks & radios
**Lìonraidhean is rèidiothan** · Guest Wi-Fi **WiFi nan aoighean** · Nearby networks **Lìonraidhean faisg air làimh** ·
Radar scan **Sgana rèideir** · All devices **Na h-uidheaman uile** · Device control **Smachd air uidheaman** ·
LAN **LAN** · IPv6 **IPv6** · Remote access **Inntrigeadh cèin** · Send through a VPN **Cuir tro VPN** · Network quality
**Càileachd an lìonraidh** · Test bench **Being-deuchainn** · Data usage **Cleachdadh dàta** · Smart Queue **Ciutha glic**
· Performance tuning **Gleusadh dèanadais** · Wi-Fi driver **Dràibhear WiFi** · Firewall **Cachaileith-theine** ·
Port forwards **Ath-stiùireadh phortan** · AdGuard Home · banIP · UPnP · About this router **Mun rùtar seo** · Router
access **Inntrigeadh dhan rùtar** · HTTPS · Upgrade **Àrdachadh** · Name & time **Ainm is àm** · Scheduled tasks
**Saothraichean air an sgeideal** · Logs **Logaichean** · Backup & reset **Lethbhreac-glèidhidh is ath-shuidheachadh** ·
Themes **Ùrlaran** · Language **Cànan**. Groups: Uidheaman · WiFi · Luaths is dàil · Lìonra · Tèarainteachd · VPN ·
Siostam · Adhartach.
