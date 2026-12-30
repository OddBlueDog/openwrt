# Russian (ru): the translators' guide

Read this before translating any namespace into Russian. LuCI's `po/ru/base.po` (and its
firewall, sqm and banip packs) is the reference; where it's stiff or inconsistent, we follow
what Android, iOS, Windows and router apps say. Same thing, same word, everywhere.

## Register and voice

- Address the reader as **вы**, always lower case (also ваш, вам). Never ты.
- **Instructions**: imperative of вы — «Введите пароль», «Выберите канал», «Включите Wi-Fi».
- **Buttons, menu actions, checkboxes and switches**: infinitive — «Сохранить», «Удалить зону»,
  «Скрыть имя сети», «Выключить Wi-Fi». Cancel is the noun «Отмена»; Discard (unsaved changes) is «Отменить».
- **Headings and labels**: nouns or noun phrases — «Ширина канала», «Резервная копия».
- **States**: short adjectives/participles agreeing with their noun — «Wi-Fi выключен», «сеть включена»,
  «правило выключено»; on their own (badges, table cells) «Вкл.» / «Выкл.» or «Включено» / «Выключено».
- Plain, friendly, short: a consumer app, not a manual. Don't calque English word order; split or
  rebuild a sentence when Russian reads better. Avoid bureaucratic «осуществляется», «данный», «производится».
- Gender with placeholders: a `{name}`, `{bands}`, `{page}` can be any gender or number, so put a noun
  in front that carries the agreement: «диапазон {bands} выключится», «устройство {name}»,
  «страница «{page}»», «зона «{name}»». Don't make a verb agree with a bare placeholder.

## Typography

- Quotes: «ёлочки», with „лапки“ inside: «Нажмите „Сохранить“». English “ ” → «».
- When a sentence names a page, setting or button, put it in «» in its nominative form:
  «на странице «Журналы»», «включите «Скрыть имя сети»». Inside a `<link>` tag, no quotes.
  Where the case would change, put a noun in front: «параметр «Поровну между устройствами»».
  Smart Queue as the feature in running text is declined, capital У, no quotes:
  «включите Умную очередь», «Умная очередь выключена». The Advanced sheet is «Дополнительно» /
  «расширенные настройки».
- **ё** is always written: ещё, всё, подключён, её, сохранён.
- Dash: « — » (em dash, spaces) between clauses; ranges keep the en dash with no spaces as English has it
  (1–65535, 22:00–07:00). Hyphenated compounds: DNS-сервер, VPN-сервер, IP-адрес, MAC-адрес, QR-код,
  Wi-Fi-адаптер (but «сеть Wi-Fi», not «Wi-Fi-сеть»).
- Decimal comma in numbers written in the text: «2,4 ГГц», «1,5 %». Times stay «22:00». Numbers in
  placeholders are formatted by the code: leave them alone.
- Percent with a space: «90 %» (as Russian `Intl` prints it). Ellipsis `…` as in English.
- **Capitals: sentence case everywhere.** Only the first word and names: «Сети поблизости»,
  «Журнал ядра», not «Журнал Ядра». интернет is lower case.
- Units (see `units.json`): Б, КБ, МБ, ГБ, ТБ, МиБ; бит/с, кбит/с, Мбит/с, Гбит/с; мс, мкс, с, мин, ч;
  МГц, ГГц, дБ, дБм, мВт. Space between the number and the unit, no full stop after them.

## Plurals

Russian needs `one few many other` in every plural (the check fails otherwise). one = 1, 21, 31…;
few = 2–4, 22–24…; many = 0, 5–20, 25–30…; other = fractions (genitive singular, like few):
`{count, plural, one {# устройство} few {# устройства} many {# устройств} other {# устройства}}`.
Keep any `=0 {…}` / `=1 {…}` the English has, and still give all four forms. If English uses
`{count}` instead of `#` inside a form, keep it so. A word not counted (ещё #) can be the same in every form.
Trap: Russian `one` also covers 21, 31… When English's `one {a device}` has no number, write
`=1 {одно устройство}` for that wording and give `one {# устройство}` with the number as well.

## Placeholders that carry phrases

- firewall's `zone.phrase.*` are in the **genitive** («роутера», «интернета», «вашей домашней сети»,
  «зоны удалённого доступа», «зоны «{name}»»), so they follow из / для / от / до: «соединения из {from}»,
  «открыт для {from}». port-forwards' `sheet.from.internet` fills the same `{from}`: write it «интернета».
  firewall's `zone.title.*` (Интернет, Домашняя сеть, Удалённый доступ, VPN) are nominative names.
- Lists and names from code are nominative: put them after a colon or a noun («зоны: {zones}»).

## Glossary

| English                          | Russian                                                 | English                     | Russian                                                    |
| -------------------------------- | ------------------------------------------------------- | --------------------------- | ---------------------------------------------------------- |
| Wi-Fi                            | Wi-Fi (masc.: «Wi-Fi включён»)                          | router / main router        | роутер / основной роутер (not маршрутизатор)               |
| network / home network           | сеть / домашняя сеть                                    | LAN                         | локальная сеть (LAN)                                       |
| network name (SSID)              | имя сети (SSID)                                         | password / admin password   | пароль / пароль администратора                             |
| band                             | диапазон (2,4 ГГц, 5 ГГц)                               | radio                       | радиомодуль                                                |
| channel / primary channel        | канал / основной канал                                  | channel width               | ширина канала                                              |
| device                           | устройство                                              | client                      | клиент (VPN-клиент; connected devices are устройства)      |
| access point (mode)              | точка доступа (режим точки доступа)                     | guest network / Guest Wi-Fi | гостевая сеть / гостевой Wi-Fi                             |
| internet                         | интернет                                                | provider (ISP)              | провайдер (интернет-провайдер)                             |
| internet connection, line        | подключение (к интернету)                               | connection (TCP, a flow)    | соединение                                                 |
| firewall                         | межсетевой экран                                        | port forward(ing)           | перенаправление порта (портов)                             |
| rule / zone                      | правило / зона                                          | DNS / DNS server / lookup   | DNS / DNS-сервер / DNS-запрос                              |
| VPN                              | VPN (VPN-сервер, через VPN)                             | gateway                     | шлюз                                                       |
| latency / delay                  | задержка                                                | jitter / packet loss        | джиттер / потери пакетов                                   |
| bandwidth                        | пропускная способность                                  | throughput, speed           | скорость                                                   |
| download (direction, speed)      | приём, скорость приёма; входящий трафик; verb скачивать | upload (direction, speed)   | отдача, скорость отдачи; исходящий трафик; verb отправлять |
| bufferbloat                      | bufferbloat (рост задержки под нагрузкой)               | Smart Queue                 | Умная очередь                                              |
| queue / flow / tin (CAKE)        | очередь / поток / корзина                               | shape, shaping              | ограничивать скорость, ограничение скорости                |
| signal / signal strength         | сигнал / уровень сигнала                                | interference / noise        | помехи / шум                                               |
| radar / radar check              | радар / проверка на радары                              | radar (DFS) channels        | радарные каналы (DFS)                                      |
| airtime                          | эфирное время                                           | transmit power              | мощность передачи                                          |
| offloading (software / hardware) | ускорение (программное / аппаратное)                    | packet steering             | распределение пакетов                                      |
| backup / restore                 | резервная копия / восстановить                          | factory reset               | сброс к заводским настройкам                               |
| upgrade / firmware (image)       | обновление прошивки / прошивка (образ прошивки)         | reboot / restart            | перезагрузить (роутер) / перезапустить (службу, Wi-Fi)     |
| log                              | журнал                                                  | settings / advanced         | настройки / дополнительно (расширенные настройки)          |
| save / apply / Save & apply      | Сохранить / Применить / Сохранить и применить           | discard / cancel / close    | Отменить / Отмена / Закрыть                                |
| on, enabled / turn on            | вкл., включено / включить                               | off, disabled / turn off    | выкл., выключено / выключить (отключить = disconnect)      |
| automatic / auto                 | автоматически / авто                                    | default                     | по умолчанию                                               |
| sign in / sign out / session     | войти / выйти / сеанс                                   | connect, join (a network)   | подключиться (к сети)                                      |
| allowlist / blocklist            | список разрешённых / список блокировки                  | feed (banIP)                | подписка                                                   |
| block / allow / drop             | блокировать / разрешить / отбрасывать                   | hit (rule)                  | срабатывание                                               |
| CPU (one core) / CPU load        | ядро / процессор                                        | memory                      | память                                                     |
| cable / wired                    | кабель / проводной                                      | address / IP / MAC address  | адрес / IP-адрес / MAC-адрес                               |
| page / tab / sheet / card        | страница / вкладка / панель / карточка                  | service                     | служба                                                     |

More terms already used (keep them): More settings → «Другие настройки»; chain → цепочка; input /
output / forward (firewall) → входящие / исходящие / пересылка; masquerading → маскарадинг; MSS clamping →
ограничение MSS; SYN flood → SYN-флуд; set (nft/IP set) → набор; entry → запись; mark (DSCP, ECN,
firewall) → метка; Multi-queue → «Несколько очередей»; ACK filter → фильтр ACK; overhead → накладные
расходы; round trip (rtt) → время туда и обратно; GRO whole / split → целиком / по частям; a device's
Wi-Fi link → связь; the air / share of the air → эфир / доля эфира; frame → кадр; beamforming →
бимформинг; hold back → сдерживать; pacing → темп; policy → политика.

## Page names (menu.json; use these exact names when other texts refer to pages)

Главная · Интернет · DNS · Режим работы · Сети и радиомодули · Гостевой Wi-Fi · Сети поблизости ·
Поиск радаров · Все устройства · Контроль устройств · Локальная сеть · IPv6 · Удалённый доступ ·
Трафик через VPN · Качество сети · Тестовый стенд · Расход трафика · Умная очередь ·
Настройка производительности · Драйвер Wi-Fi · Межсетевой экран · Перенаправление портов ·
AdGuard Home · banIP · UPnP · О роутере · Доступ к роутеру · HTTPS · Обновление прошивки ·
Имя и время · Задачи по расписанию · Журналы · Резервная копия и сброс · Темы · Язык.

Menu groups: Устройства · Wi-Fi · Скорость и задержка · Сеть · Безопасность · VPN · Система ·
Дополнительно. Log tabs: Системный журнал · Журнал ядра · Журнал Wi-Fi · Журнал радаров ·
Журнал отладки · Журнал DNS · Журнал banIP · Отчёты о сбоях.
