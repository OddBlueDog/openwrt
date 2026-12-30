# Korean (ko): the translation guide

Follow this over your own habits, so every page reads as one product.

## Register

- Statements, hints and descriptions: polite 합니다체 ("연결이 끊어집니다.", "공유기가 응답하지 않습니다.").
- Instructions end in -세요, as Samsung, Google and LuCI's Korean do ("다시 시도하세요."). Never -십시오, 반말 or 당신.
- Confirm questions: -ㄹ까요? ("Wi-Fi를 끌까요?"). Their action button is a short noun form ("Wi-Fi 끄기").
- Buttons, labels, headings, menu items: short noun forms, no ending, no period (저장, 취소, 네트워크 이름, Wi-Fi 켜기, 다시 시도).
- States: noun forms (켜짐, 꺼짐, 연결됨, 알 수 없음). In progress: "~ 중…" with English's "…" ("저장 중…", "불러오는 중…").
- Leave out "you/your" where Korean doesn't need it. "Your own" lists and feeds: 내 (내 목록). This device = 이 기기; this router = 이 공유기.
- Translate the meaning, not the words. A colon may stay in short texts ("꺼짐: 스위치로 켜세요."); in long sentences prefer two sentences or a connective (-므로, -면, -고).

## Punctuation and spacing

- “ ” wherever English has “ ” (quoted text, input, messages). ‘ ’ around a page, section or button name in a sentence: "‘저장’을 누르세요", "‘보안’의 ‘공유기 접속’ 페이지". Korean needs no apostrophe.
- Standard 띄어쓰기. Particles attach directly to Latin words, numbers and placeholders (Wi-Fi를, {name}에서).
- After a Latin word the particle follows its Korean sound: Wi-Fi를, DNS를, CAKE를, LuCI를, banIP를, MilkFlint를, IPv6를, SSH를, WireGuard를; VPN을, LAN을, WAN을, MAC을, SQM을, UPnP를.
- After a placeholder whose last sound is unknown ({name}, {bands}, {ssid}): use invariant particles (의, 에, 에서, 도, 만, 까지, 부터, 보다) or restructure ("{name} 언어"); only if that fails, paired forms 을(를), 이(가), 은(는), 와(과), (으)로.
- Native counters take no space: #분, #초, #시간, #일, #개, #대 (devices), #자 (characters), #번. Units keep a space as in `units.json`: 5 GHz, 80 MHz, -60 dBm, 100 Mbps, 2 MB. Percent: 90%.
- Ranges: "~" with no spaces ("1~32자", "{start}~{stop}", "채널 {first}~{last}"); input syntax keeps its hyphen (8000-8010).
- "X of Y": "{y}개 중 {x}개" in sentences, "{x}/{y}" in tight labels. "&" in titles: 및. Lists: ", ".
- No capitals in Korean; Latin names keep their own case. Sentences end with "."; headings and buttons don't.
- No space before an opening parenthesis after a word: 자동(CCMP), WPA2/WPA3(권장), 기본값({value}). Time with a number: #초, #분, #시간 ("{n} s" = {n}초); ms and µs keep the space (20 ms).

## Plurals

Korean has only `other`: write `{n, plural, other {…}}`, dropping `one` (keep `=0`/`=1` only when they say something else, like "없음"). Put # with a counter: `{n, plural, other {기기 #대}}`. When English's options differ only in agreement (it/them, turns/turn), write one neutral text. `select` options stay exactly as they are, even one called `one`.

## Glossary

| English                                    | Korean                                                                      |
| ------------------------------------------ | --------------------------------------------------------------------------- |
| Wi-Fi · wireless                           | Wi-Fi (never 와이파이 or WLAN) · 무선                                       |
| router (this one, the main one)            | 공유기 (메인 공유기). Routing = 라우팅                                      |
| router mode · access point (mode)          | 공유기 모드 · AP (AP 모드)                                                  |
| network · network name (SSID)              | 네트워크 · 네트워크 이름 (SSID)                                             |
| password · admin password                  | 비밀번호 · 관리자 비밀번호                                                  |
| band · channel · primary channel           | 대역 (5 GHz 대역) · 채널 · 주 채널                                          |
| channel width                              | 채널 폭 (LuCI)                                                              |
| radio                                      | 무선 장치 (the hardware); radio settings = 무선 설정                        |
| device · client · station                  | 기기 (counter 대). 클라이언트 only for a protocol's client (VPN 클라이언트) |
| guest network · Guest Wi-Fi · home network | 게스트 네트워크 · 게스트 Wi-Fi · 홈 네트워크                                |
| internet · provider (ISP) · line           | 인터넷 · 통신사 · 회선. Other providers: VPN 업체, DNS 서비스               |
| connect/join · disconnect · reconnect      | 연결하다 · 연결이 끊어지다 · 다시 연결되다                                  |
| cable, wired · Ethernet · modem            | 유선 (유선으로 연결된 기기) · 이더넷 · 모뎀                                 |
| firewall · port forwarding · rule · zone   | 방화벽 · 포트 포워딩 · 규칙 · 영역                                          |
| allow · block · silently block (drop)      | 허용 · 차단 · 조용히 차단                                                   |
| allowlist · blocklist · feed (banIP)       | 허용 목록 · 차단 목록 · 피드                                                |
| DNS · VPN · NAT · masquerading             | DNS · VPN · NAT · 마스커레이딩                                              |
| latency · jitter · packet loss             | 지연 시간 (tight labels: 지연) · 지터 · 패킷 손실                           |
| bandwidth · throughput · speed             | 대역폭 · 처리량 · 속도                                                      |
| upload · download (also Up/Down)           | 업로드 · 다운로드                                                           |
| bufferbloat · Smart Queue · queue          | 버퍼블로트 · 스마트 큐 · 큐                                                 |
| shaping · flow · ECN mark                  | 셰이핑 (셰이핑하다) · 플로우 · ECN 표시                                     |
| packet · dropped                           | 패킷 · 드롭 (드롭된 패킷)                                                   |
| signal · noise · interference              | 신호 · 잡음 · 간섭                                                          |
| radar · radar scan · DFS                   | 레이더 · 레이더 스캔 · DFS                                                  |
| airtime · transmit power                   | 에어타임 · 송신 전력                                                        |
| offloading · packet steering               | 오프로딩 (플로우/하드웨어 오프로딩) · 패킷 스티어링                         |
| backup · restore · reset                   | 백업 · 복원 · 초기화 (factory reset = 공장 초기화)                          |
| upgrade · firmware (image)                 | 업그레이드 · 펌웨어 (이미지)                                                |
| restart, reboot                            | 재시작 (the router and services alike)                                      |
| log · settings · advanced                  | 로그 · 설정 · 고급                                                          |
| save · apply · save & apply                | 저장 · 적용 · 저장 및 적용                                                  |
| discard, revert · cancel · close           | 되돌리기 · 취소 · 닫기                                                      |
| on · off (states)                          | 켜짐 · 꺼짐                                                                 |
| turn on · turn off                         | 켜기 · 끄기 (sentences: 켜다 · 끄다)                                        |
| enabled · disabled                         | 켜짐 · 꺼짐 (a choice in a list: 사용 · 사용 안 함)                         |
| automatic · default · custom · recommended | 자동 · 기본값 · 사용자 지정 · 권장                                          |
| sign in · sign out, log out                | 로그인 · 로그아웃                                                           |
| address · MAC address · hostname           | 주소 (IP 주소) · MAC 주소 · 호스트 이름                                     |
| lease · prefix · subnet · gateway          | 임대 · 접두사 · 서브넷 · 게이트웨이                                         |
| port · interface · kernel · driver         | 포트 · 인터페이스 · 커널 · 드라이버                                         |
| schedule · every day · weekdays · weekends | 예약 · 매일 · 평일 · 주말                                                   |
| edit · delete · add · rename               | 편집 · 삭제 · 추가 · 이름 변경                                              |
| try again · reload · unknown · error       | 다시 시도 · 새로고침 · 알 수 없음 · 오류                                    |
| crash · crash report · certificate         | 충돌 · 충돌 보고서 · 인증서                                                 |

Also settled in the first namespaces: X only (label) = X 전용 · or newer = 이상 · and older = 및 이전 · More settings = 추가 설정 · Show all / Show fewer = 모두 보기 / 간단히 보기 · e.g. = 예: · "X by default." = 기본값은 X입니다. · In OpenWrt's terms = OpenWrt 용어로는 · set elsewhere = 다른 곳에서 설정됨 · source / destination = 출발지 / 목적지 · input / output / forward (firewall) = 입력 / 출력 / 전달 · MSS clamping = MSS 클램핑 · hits (firewall rule) = 일치 (#회); hits (banIP) = 차단 횟수 · set (nftables) = 세트 · entry = 항목 · catalogue = 카탈로그 · registry = 등록 기관 · false positive = 오탐 · flood = 플러드 · import / export = 가져오기 / 내보내기 · look up = 조회 · done = 완료 · link (Wi-Fi) = 링크 · class = 등급 · frame = 프레임 · power save = 절전 · CAKE tin = 등급 (bulk 대량, best effort 최선형, video 영상, voice 음성) · fibre = 광랜 · Saved. = 저장했습니다. · validation hints = "1~32자로 입력하세요."

## Page names (menu.json)

Groups: 기기 · Wi-Fi · 속도 및 지연 · 네트워크 · 보안 · VPN · 시스템 · 고급.

홈 (Home) · 인터넷 · DNS · 동작 모드 (Operating mode) · 네트워크 및 무선 (Networks & radios) · 게스트 Wi-Fi · 주변 네트워크 (Nearby networks) · 레이더 스캔 · 모든 기기 (All devices) · 기기 제어 (Device control) · LAN · IPv6 · 원격 접속 (Remote access) · VPN으로 보내기 (Send through a VPN) · 네트워크 품질 · 테스트 벤치 (Test bench) · 데이터 사용량 (Data usage) · 스마트 큐 · 성능 튜닝 (Performance tuning) · Wi-Fi 드라이버 · 방화벽 · 포트 포워딩 (Port forwards) · AdGuard Home · banIP · UPnP · 공유기 정보 (About this router) · 공유기 접속 (Router access) · HTTPS · 업그레이드 · 이름 및 시간 (Name & time) · 예약 작업 (Scheduled tasks) · 로그 · 백업 및 초기화 (Backup & reset) · 테마 · 언어.

Refer to a page in a sentence by its Korean name in ‘ ’: "‘동작 모드’ 페이지에서".
