# Welsh (cy) translation guide

LuCI has no Welsh. Sources, in order: Microsoft's Welsh terminology and Welsh style guide, TermCymru, Porth Termau Cenedlaethol, Firefox and Windows in Welsh. These decisions are final: follow them, don't reopen them.

**Register.** Address the reader as _chi_. Sentences that tell someone what to do use the polite imperative (_-wch_): ‘Dewiswch’, ‘Rhowch’, ‘Ailgychwynnwch’, ‘Trowch … ymlaen’. Buttons, menu items, tabs and checkbox labels use the verb-noun: ‘Cadw’, ‘Canslo’, ‘Ychwanegu rheol’, ‘Ailgychwyn nawr’. Headings stay noun phrases. Write natural modern Welsh, not formal written Welsh: negatives without _ni/nid_ (‘Dyw’r llwybrydd ddim yn ymateb’, ‘Does dim cyfrinair’, ‘Wnaeth y llwybrydd ddim cadw’r iaith’). Error titles: ‘Methu …’ (‘Methu llwytho’r gosodiadau’), ‘Wedi methu’ for _failed_. Progress texts: ‘Wrthi’n …’ (‘Wrthi’n cadw…’). Use _gallu_ for _can/able_, _cael_ for _may/allowed_.

**Typography.** Quotation marks ‘ ’, nested “ ”. Apostrophe: the typographic ’ everywhere (‘i’r’, ‘wedi’i’, ‘dyw’r’), never a straight one. Keep the English `…` and `·`. No `&` in Welsh: use _a_ (aspirate mutation: ‘a chyflymder’, ‘a thema’) or _ac_ before a vowel (‘ac amser’). Sentence case in titles and buttons, as in the English: only the first word and names take capitals. _y rhyngrwyd_ and _y we_ in lower case. Plural of an acronym: add -s (‘VLANs’, ‘SSIDs’).

**Names and units.** Product, protocol and standard names stay as in English (see the brief); _Wi-Fi_ stays _Wi-Fi_ (masculine: ‘y Wi-Fi’). Units are as in `units.json`: B, KB, MB, GB, TB, bit/s, kbit/s, Mbit/s, Gbit/s (Microsoft's _MDid/e_ is rarely seen, so we don't use it). Times: ‘eiliad’, ‘munud’, ‘awr’, ‘diwrnod’.

**Numbers and plurals.** Welsh needs `zero one two few many other`. A noun after a numeral is singular, and a numeral's mutation can't be shown on a digit, so use these patterns (`#` is the number):

- Things counted (devices, rules, networks, addresses, lists): `zero {dim dyfeisiau}` (dim + plural, no mutation), `one {un ddyfais}` (_un_ in words + singular; a feminine noun soft-mutates except _ll_/_rh_: ‘un ddyfais’, ‘un wlad’, ‘un rheol’, ‘un rhwydwaith’), and `two`, `few`, `many`, `other` all `{# o ddyfeisiau}` (# + _o_ + soft-mutated plural: ‘o rwydweithiau’, ‘o reolau’, ‘o gyfeiriadau’, ‘o restrau’, ‘o gleientiaid’, ‘o becynnau’, ‘o byrth’, ‘o wledydd’).
- Units of time and measure: `# + singular` in every form, no _o_: ‘# eiliad’, ‘# munud’, ‘# awr’, ‘# diwrnod’, ‘# ffrâm’.
- When the sentence needs the number even at 0 (a total, a counter), zero may be `{# o ddyfeisiau}`. Keep an English `=0`/`=1` option, translated, as an extra.
- Verbs don't agree with a following plural: ‘Mae # o ddyfeisiau wedi’u rhwystro’.

**Placeholders and mutations.** A value (`{name}`, `{n}`) can't mutate, so don't put it straight after a word that causes a mutation (_i, o, at, gan, dan, â, a, ei, dau/dwy_), or as the object of an inflected verb (‘dewiswch {name}’). Name what it is first (‘i’r ddyfais {name}’, ‘o’r rhwydwaith {name}’), or use _ar gyfer_, _yn ôl_, a colon. Before a number, ‘o {limit}’ is fine.

**Search words** (`*.keywords`): Welsh words a person would type, lower case, without the mutations (‘dyfais’, ‘cyfrinair’), and without repeating the English ones.

## Glossary

| English                         | Welsh                                                        | English                          | Welsh                                                  |
| ------------------------------- | ------------------------------------------------------------ | -------------------------------- | ------------------------------------------------------ |
| Wi-Fi                           | Wi-Fi (m)                                                    | router                           | llwybrydd (m), pl. llwybryddion                        |
| network                         | rhwydwaith (m), pl. rhwydweithiau                            | network name (SSID)              | enw’r rhwydwaith (SSID)                                |
| password                        | cyfrinair (m), pl. cyfrineiriau                              | band                             | band (m), pl. bandiau                                  |
| channel                         | sianel (f), pl. sianeli                                      | channel width                    | lled sianel                                            |
| device                          | dyfais (f), pl. dyfeisiau                                    | client                           | cleient (m), pl. cleientiaid; _dyfais_ in plain text   |
| access point                    | pwynt mynediad (m)                                           | guest network, Guest Wi-Fi       | rhwydwaith gwesteion, Wi-Fi gwesteion                  |
| internet                        | y rhyngrwyd (m)                                              | provider (ISP)                   | darparwr (m); in full: darparwr rhyngrwyd              |
| firewall                        | mur cadarn (m)                                               | port                             | porth (m), pl. pyrth                                   |
| port forwarding; a port forward | anfon pyrth ymlaen; rheol anfon ymlaen (f)                   | rule                             | rheol (f), pl. rheolau                                 |
| zone (firewall)                 | cylchfa (f), pl. cylchfaoedd (_parth_ is a domain)           | DNS server                       | gweinydd DNS (m)                                       |
| VPN                             | VPN (m)                                                      | latency                          | hwyrni (m)                                             |
| bandwidth                       | lled band (m)                                                | throughput                       | trwybwn (m)                                            |
| upload, download                | llwytho i fyny, llwytho i lawr; short labels: I fyny, I lawr | bufferbloat                      | bufferbloat (kept, m)                                  |
| Smart Queue                     | Ciw clyfar                                                   | queue                            | ciw (m), pl. ciwiau                                    |
| signal                          | signal (m), pl. signalau                                     | interference                     | ymyriant (m)                                           |
| radar                           | radar (m)                                                    | backup; back up                  | copi wrth gefn (m); gwneud copi wrth gefn              |
| restore                         | adfer                                                        | firmware                         | cadarnwedd (f)                                         |
| upgrade                         | uwchraddio                                                   | reboot, restart                  | ailgychwyn                                             |
| reset; factory settings         | ailosod; gosodiadau’r ffatri                                 | log                              | log (m), pl. logiau                                    |
| settings; a setting             | gosodiadau; gosodiad (m)                                     | save                             | Cadw                                                   |
| apply                           | Rhoi ar waith (‘Cadw a rhoi ar waith’)                       | discard                          | Gwaredu                                                |
| cancel                          | Canslo                                                       | close                            | Cau                                                    |
| on (a state); turn on; enable   | Ymlaen; troi … ymlaen; galluogi                              | off (a state); turn off; disable | I ffwrdd; diffodd; analluogi                           |
| automatic                       | Awtomatig                                                    | default                          | rhagosodiad (m); ‘(rhagosodiad)’ after a choice        |
| address                         | cyfeiriad (m), pl. cyfeiriadau                               | gateway                          | adwy (f)                                               |
| connection                      | cysylltiad (m), pl. cysylltiadau                             | traffic                          | traffig (m)                                            |
| packet; frame                   | pecyn (m), pl. pecynnau; ffrâm (f), pl. fframiau             | flow                             | llif (m), pl. llifoedd                                 |
| speed                           | cyflymder (m)                                                | block; blocked                   | rhwystro; wedi’i rwystro                               |
| list; allowlist; blocklist      | rhestr (f), pl. rhestrau; rhestr caniatáu; rhestr rhwystro   | country                          | gwlad (f), pl. gwledydd                                |
| sign in; sign out               | mewngofnodi; allgofnodi                                      | advanced; More settings; custom  | uwch (‘Gosodiadau uwch’); Rhagor o osodiadau; personol |
| link (radio link)               | cyswllt (m)                                                  | rate                             | cyfradd (f), pl. cyfraddau                             |
| interface (network)             | rhyngwyneb (m)                                               | driver; kernel                   | gyrrwr (m); cnewyllyn (m)                              |
| airtime                         | amser awyr (m)                                               | tin (CAKE)                       | tun (m), pl. tuniau                                    |
| certificate                     | tystysgrif (f)                                               | encrypted                        | wedi’i amgryptio                                       |

## Page names (menu.json)

| English            | Welsh                     | English                          | Welsh                  |
| ------------------ | ------------------------- | -------------------------------- | ---------------------- |
| Home               | Hafan                     | Internet                         | Rhyngrwyd              |
| DNS                | DNS                       | Operating mode                   | Modd gweithredu        |
| Networks & radios  | Rhwydweithiau a radios    | Guest Wi-Fi                      | Wi-Fi gwesteion        |
| Nearby networks    | Rhwydweithiau cyfagos     | Radar scan                       | Sgan radar             |
| All devices        | Pob dyfais                | Device control                   | Rheoli dyfeisiau       |
| LAN; IPv6          | LAN; IPv6                 | Remote access                    | Mynediad o bell        |
| Send through a VPN | Anfon drwy VPN            | Network quality                  | Ansawdd y rhwydwaith   |
| Test bench         | Mainc brofi               | Data usage                       | Defnydd data           |
| Smart Queue        | Ciw clyfar                | Performance tuning               | Tiwnio perfformiad     |
| Wi-Fi driver       | Gyrrwr Wi-Fi              | Firewall                         | Mur cadarn             |
| Port forwards      | Anfon pyrth ymlaen        | AdGuard Home; banIP; UPnP; HTTPS | unchanged              |
| About this router  | Manylion y llwybrydd      | Router access                    | Mynediad i’r llwybrydd |
| Upgrade            | Uwchraddio                | Name & time                      | Enw ac amser           |
| Scheduled tasks    | Tasgau wedi’u hamserlennu | Logs                             | Logiau                 |
| Backup & reset     | Copi wrth gefn ac ailosod | Themes; Language                 | Themâu; Iaith          |

Menu groups: Dyfeisiau, Wi-Fi, Cyflymder a hwyrni, Rhwydwaith, Diogelwch, VPN, System, Uwch.
