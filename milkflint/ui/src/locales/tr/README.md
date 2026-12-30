# Turkish (tr) translation guide

Every Turkish file follows these decisions. Don't change them; ask the owner if one seems wrong.

## Register and voice

- Polite **siz** throughout: possessives in -(ı)nız (ağınız, cihazlarınız), instructions in the -(y)In imperative (Kaydedin, Seçin, Açın). Never "sen".
- **Buttons and menu actions**: the bare verb stem, short: Kaydet, İptal, Sil, Ekle, Kapat, Wi-Fi’ı aç, Yeniden başlat. Switch/checkbox labels that are actions also take the stem ("Radar kanallarını kullan").
- **Confirm dialogs**: the title is a passive question, the button the stem: "Wi-Fi kapatılsın mı?" → "Wi-Fi’ı kapat"; "{name} silinsin mi?" → "Sil".
- **States and badges**: adjectives or nouns: Açık, Kapalı, Çevrimiçi, Başlatılamadı. In-progress texts: present continuous passive plus the English "…": "Kaydediliyor…", "Yükleniyor…".
- **Errors and hints**: short and plain: "1 ile 32 karakter kullanın.", "Bir port (1–65535) ya da 8000-8010 gibi bir aralık." Use "Lütfen" only where the English says "Please".
- Keep the friendly, brief English tone; rephrase freely into natural Turkish word order (verb last), never word for word.

## Grammar traps

- **Never glue a suffix to a placeholder** (`{name}’e`): the value is unknown, so vowel harmony can't be chosen. Leave the placeholder in the bare form and let a following word carry the case: "{band} bandında", "{name} adlı cihaz", "{bands} üzerindeki cihazlar", "{zone} bölgesindeki cihazlar", "{page} sayfası". Numbers are the exception only when the counted noun follows ("# kural").
- **A noun after a number stays singular**: "3 cihaz", "# kural". Plurals need `one` and `other`; write both, even when identical: `{n, plural, one {# cihaz} other {# cihaz}}`.
- Suffixes on names and abbreviations follow pronunciation, after an apostrophe: DNS’e, VPN’e, SSID’yi, IP’ye, CAKE’i, LuCI’de, OpenWrt’nin, MilkFlint’in, banIP’nin, WED’i, Wi-Fi’ı / Wi-Fi’a / Wi-Fi’da / Wi-Fi’ın (read "vay-fay"), Ethernet’i.
- "the router" as a subject is "yönlendirici"; "this device" (the one reading the page) is "bu cihaz".

## Typography and casing

- Quotes: “ ” outside, ‘ ’ inside. The apostrophe is always ’ (U+2019), never ASCII ' (ICU treats it as a quote).
- No space before `: ; ! ?`. Keep the English's colons; lower case after a colon, as in the English.
- **Sentence case** for titles, headings, buttons and labels, as in the English ("Yakındaki ağlar", not "Yakındaki Ağlar"). Feature names keep their capitals: Akıllı Kuyruk, Remote access → Uzaktan erişim (lower case mid-sentence).
- Turkish casing: i ↔ İ, ı ↔ I ("İnternet", "İptal"). "internet" is lower case mid-sentence.
- Numbers you write yourself: decimal comma ("2,4 GHz", "1,5"), percent sign first ("%90", "%1 ile %100 arası"). Values a user types (e.g. "50ms", "4mb", "0xff", "22:00") stay exactly as in the English. Ranges keep the en dash.
- Units: B, KB, MB, GB, TB; bit/sn, kbit/sn, Mbit/sn, Gbit/sn; ms, µs, sn (seconds), dk (minutes), saat; dB, dBm, MHz, GHz, mW unchanged. "byte" in words is "bayt". "e.g." is "ör." or "örneğin".
- `&` in titles becomes "ve".

## Search words (`*.keywords`)

Lower case Turkish words a person would type, space-separated, not repeating the English. The search ignores accents (ş = s, ö = o), but not ı vs i.

## Glossary

| English                                          | Turkish                                                         |
| ------------------------------------------------ | --------------------------------------------------------------- |
| Wi-Fi · wireless                                 | Wi-Fi · kablosuz                                                |
| router · access point · operating mode           | yönlendirici · erişim noktası · çalışma modu                    |
| network · network name (SSID) · hidden           | ağ · ağ adı (SSID) · gizli                                      |
| password · admin password                        | şifre · yönetici şifresi (never "parola")                       |
| band · channel · channel width · primary channel | bant (5 GHz bandı) · kanal · kanal genişliği · ana kanal        |
| device · client · station                        | cihaz · istemci (prefer "cihaz") · cihaz                        |
| guest network · Guest Wi-Fi                      | misafir ağı                                                     |
| internet · provider (ISP)                        | internet · internet servis sağlayıcısı, short "sağlayıcı(nız)"  |
| connection · address · port · interface          | bağlantı · adres · port · arayüz                                |
| firewall · rule · zone · chain                   | güvenlik duvarı · kural · bölge · zincir                        |
| port forwarding · a port forward                 | port yönlendirme · port yönlendirmesi                           |
| allow · block · silently block                   | izin ver · engelle · sessizce engelle                           |
| input · output · forward(ing) (zones)            | giriş · çıkış · yönlendirme                                     |
| masquerading · MSS clamping                      | maskeleme · MSS sınırlama                                       |
| latency · jitter · packet loss                   | gecikme · gecikme dalgalanması (jitter) · paket kaybı           |
| bandwidth · throughput · speed                   | bant genişliği · aktarım hızı · hız                             |
| download · upload (Down / Up labels)             | indirme · yükleme (İndirme / Yükleme)                           |
| bufferbloat                                      | bufferbloat (explain as "arabellek şişmesi" once if needed)     |
| Smart Queue · queue · shaping · flow · packet    | Akıllı Kuyruk · kuyruk · (trafik) şekillendirme · akış · paket  |
| tin (CAKE)                                       | sınıf (priority tins: öncelik sınıfları)                        |
| flow offloading (software / hardware)            | akış hızlandırma (yazılımsal / donanımsal)                      |
| packet steering                                  | paket dağıtımı                                                  |
| signal · noise · interference · SNR              | sinyal · gürültü · parazit · SNR                                |
| radar · radar check (CAC) · radar channels       | radar · radar kontrolü · radar kanalları                        |
| transmit power · beamforming · airtime           | iletim gücü · hüzme oluşturma · yayın süresi                    |
| power save · wake time (TWT)                     | güç tasarrufu · uyanma zamanı                                   |
| Wi-Fi driver · firmware · chip                   | Wi-Fi sürücüsü · ürün yazılımı · çip                            |
| backup · restore · factory reset                 | yedek / yedekleme · geri yükleme · fabrika ayarlarına sıfırlama |
| upgrade · image (firmware)                       | yükseltme · imaj (ürün yazılımı imajı)                          |
| reboot / restart                                 | yeniden başlat(ma)                                              |
| log · system log · kernel log                    | günlük · sistem günlüğü · çekirdek günlüğü                      |
| settings · advanced · more settings              | ayarlar · gelişmiş · diğer ayarlar                              |
| save · apply · save & apply                      | Kaydet · Uygula · Kaydet ve uygula                              |
| discard · cancel · close · delete · edit         | Vazgeç · İptal · Kapat · Sil · Düzenle                          |
| on / off (state) · turn on / off                 | Açık / Kapalı · aç / kapat                                      |
| enabled / disabled                               | etkin / devre dışı                                              |
| automatic · Auto (option) · default              | otomatik · Otomatik · varsayılan                                |
| custom · none · unknown                          | özel · yok · bilinmiyor                                         |
| sign in · sign out · session                     | Giriş yap · Çıkış yap · oturum                                  |
| hostname · DHCP lease                            | cihaz adı (technical: ana bilgisayar adı) · DHCP kirası         |
| allowlist · blocklist · feed (banIP)             | izin listesi · engel listesi · liste                            |
| look up · lookup                                 | sorgula · sorgu                                                 |
| schedule · scheduled task                        | zamanlama · zamanlanmış görev                                   |
| data usage · speed test                          | veri kullanımı · hız testi                                      |
| update (lists) · CPU · memory                    | güncelleme · CPU (işlemci) · bellek                             |

## Page names (menu `page.*.title`)

Home: Ana sayfa · Internet: İnternet · DNS: DNS · Operating mode: Çalışma modu · Networks & radios: Ağlar ve radyolar · Guest Wi-Fi: Misafir ağı · Nearby networks: Yakındaki ağlar · Radar scan: Radar taraması · All devices: Tüm cihazlar · Device control: Cihaz denetimi · LAN: LAN · IPv6: IPv6 · Remote access: Uzaktan erişim · Send through a VPN: VPN üzerinden gönder · Network quality: Ağ kalitesi · Test bench: Test düzeneği · Data usage: Veri kullanımı · Smart Queue: Akıllı Kuyruk · Performance tuning: Performans ayarları · Wi-Fi driver: Wi-Fi sürücüsü · Firewall: Güvenlik duvarı · Port forwards: Port yönlendirme · AdGuard Home · banIP · UPnP · About this router: Bu yönlendirici hakkında · Router access: Yönlendirici erişimi · HTTPS · Upgrade: Yükseltme · Name & time: Ad ve saat · Scheduled tasks: Zamanlanmış görevler · Logs: Günlükler · Backup & reset: Yedekleme ve sıfırlama · Themes: Temalar · Language: Dil

Menu groups: Cihazlar · Wi-Fi · Hız ve gecikme · Ağ · Güvenlik · VPN · Sistem · Gelişmiş

When a text names a page (e.g. "on the Logs page"), use these names: "<link>Günlükler</link> sayfasında".
