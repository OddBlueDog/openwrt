# Japanese (ja) translation guide

Everyone translating into Japanese follows this. When in doubt: write what
iOS, Windows and Buffalo/NEC Aterm routers would show a home user.

## Register

- Sentences (hints, notes, dialogs, errors) in です・ます: 「保存すると再起動します。」
  Instructions end in 〜してください. Questions in dialogs: 「Wi-Fiをオフにしますか？」
- Never address the reader as あなた. Drop "you/your", or write お使いの / この where it
  is needed (「お使いのデバイス」「このルーター」). No heavy keigo (no いただけます).
- Buttons and short labels: a noun or the plain form, no 。: 保存, キャンセル, 削除, 追加,
  閉じる, 再試行, 再読み込み. A phrase action is plain dictionary form:
  「Wi-Fiをオフにする」「設定する」「変更する」.
- Headings, titles, table headers, options: noun phrases, no 。. Fragment hints
  ("Slow: only for old devices.") become です・ます sentences.
- 有効/無効 for enabled/disabled; オン/オフ for switches and on/off states. Errors:
  〜できませんでした。/ 〜できません。
- English joins clauses with ":" a lot. In Japanese use 。 and a new sentence, or
  〜ため / 〜ので, not a colon. Keep "：" only for "label: value".
- Kana for ください, できる, すべて, ほか, とき, こと, ため, など, まで, もう一度, ある, いる.
  Long vowels written out: ルーター, サーバー, ユーザー, プロバイダー, ドライバー, フィルター,
  エントリー, カテゴリー. But: メモリ, インターフェース, プロキシ.

## Typography and spacing

- Full-width 、。？！（）「」：. Avoid ！ in general. Quotes: 「」, nested 『』. English “ ”
  becomes 「」. No apostrophes (names like Apple's keep theirs).
- **No space between Japanese and Latin letters, digits or placeholders**, as iOS,
  Windows and Buffalo/Aterm do: 「Wi-Fiをオフにする」「{name}を削除しますか？」「8〜63文字」.
  Between two Latin words keep the space (AdGuard Home, Wi-Fi 6), and keep a space
  between a number and a Latin unit as English has it: 5 GHz, 20 MHz, 54 Mbps.
- Ranges: 〜 (U+301C): 「1〜32文字」「{first}〜{last}」; keep typed examples (8000-8010).
  Keep …, ·, /, emoji, symbols. No ・ inside a term: スマートキュー, ゲストネットワーク.
- Units: Mbps, kbps, Gbps, bps for rates (as Japanese routers and providers write
  them); B, KB, MB, GB, TB; ms, s for seconds in tables, 秒/分/時間 in sentences.
- Plurals: Japanese has only `other`. Drop `one`, `two`, `few`, `many`; keep `=0`/`=1`
  only if they say something different (「なし」). Keep `#` next to its counter: 「#分」「#件」「#台」.
  Counters: devices 台, lists/entries/rules/items/changes 件, zones/chains/sets 個, times 回,
  minutes 分, hours 時間.

## Glossary

- Wi-Fi: Wi-Fi = Wi-Fi · network = ネットワーク · network name (SSID) = ネットワーク名（SSID）
  · password = パスワード · band = 周波数帯 · channel = チャンネル · channel width = チャンネル幅
  · radio = 無線 (radio settings = 無線設定) · transmit power = 送信出力 · signal = 電波
  (signal strength = 電波強度) · interference = 干渉 · noise = ノイズ · radar = レーダー
  · radar check = レーダーチェック · radar channels (DFS) = レーダーチャンネル（DFS）
  · access point = アクセスポイント · guest network = ゲストネットワーク · Guest Wi-Fi = ゲストWi-Fi
  · join / connect = 接続する · security (Wi-Fi) = セキュリティ · cipher = 暗号方式 · airtime = 通信時間 (エアタイム in the driver's technical terms)
- Devices: device = デバイス (never 機器/端末) · client = デバイス; クライアント only for
  software (VPN client, DHCP client) · router = ルーター · main router = メインルーター
  · home network = ホームネットワーク · address = アドレス (IP address = IPアドレス, MAC address = MACアドレス)
  · interface = インターフェース · port = ポート · hostname = ホスト名 · lease = リース
- Internet: internet = インターネット · provider (ISP) = プロバイダー · line (internet line) = 回線
  · connection = 接続 · traffic = 通信 (トラフィック only in technical text) · DNS server = DNSサーバー
  · VPN = VPN · remote access = リモートアクセス
- Speed: latency = 遅延 · bandwidth = 帯域幅 · throughput = スループット · speed = 速度
  · download / upload = ダウンロード / アップロード; the short Down / Up labels = 下り / 上り
  · bufferbloat = バッファブロート · Smart Queue = スマートキュー · queue = キュー
  · shaping / shape = シェーピング / シェーピングする · packet = パケット · flow = フロー
  · offloading = オフロード · packet steering = パケットステアリング · CPU core = CPUコア
  · Smart Queue: tin = 優先度クラス · Bulk / Best effort / Video / Voice = バルク / ベストエフォート / 動画 / 音声
  · overhead = オーバーヘッド · link layer = リンク層 · connection type = 回線の種類 · fibre = 光回線
  · Wi-Fi driver: airtime = エアタイム · pacing = ペーシング · frame = フレーム · power save = 省電力 · primary channel = プライマリ
- Security: firewall = ファイアウォール · port forwarding / port forward = ポート転送 · rule = ルール
  · zone = ゾーン · allow / block / silently block (accept/reject/drop) = 許可 / ブロック /
  応答せずにブロック · blocklist = ブロックリスト · allowlist = 許可リスト · feed (banIP) = フィード
  · blocked = ブロック済み · threat = 脅威 · attack = 攻撃
  · source / destination = 送信元 / 宛先 · input / output / forward (policies) = 受信 / 送信 / 転送
  · masquerading = マスカレード · rate limit = レート制限 · hits = ヒット数 · browser = ブラウザー
  · banIP: Your lists = マイリスト · Protection = 保護 · Activity = アクティビティ · entry = エントリー
  · In / Out / Both = 受信 / 送信 / 双方向 · Unblock = ブロック解除 · Always allow = 常に許可 · false positive = 誤検知
- System: settings = 設定 · advanced = 詳細設定 · backup = バックアップ · restore = 復元
  · firmware = ファームウェア · upgrade (firmware) = ファームウェア更新; update (lists, etc.) = 更新
  · factory settings = 工場出荷時の設定 · reboot / restart = 再起動 · log = ログ
  · schedule = スケジュール · default = デフォルト · recommended = 推奨 · status = 状態
  · error = エラー · package = パッケージ · memory = メモリ · sign in / sign out = ログイン / ログアウト
- Actions: save = 保存 · apply = 適用 · Save & apply = 保存して適用 · discard = 破棄
  · revert = 元に戻す · cancel = キャンセル · close = 閉じる · edit = 編集 · delete / remove = 削除
  · add = 追加 · try again = 再試行 · reload = 再読み込み · turn on / off = オンにする / オフにする
  · enabled / disabled = 有効 / 無効 · on / off = オン / オフ · automatic, Auto = 自動 · none = なし

## Page names (menu.json `page.*.title`, in that file's order) and menu groups

ホーム · インターネット · DNS · 動作モード · ネットワークと無線 · ゲストWi-Fi · 周辺のネットワーク ·
レーダースキャン · すべてのデバイス · デバイスの利用制限 · LAN · IPv6 · リモートアクセス · VPN経由の通信 ·
ネットワーク品質 · テストベンチ · データ使用量 · スマートキュー · パフォーマンス調整 · Wi-Fiドライバー ·
ファイアウォール · ポート転送 · AdGuard Home · banIP · UPnP · このルーターについて · ルーターへのアクセス ·
HTTPS · ファームウェア更新 · 名前と時刻 · スケジュールタスク · ログ · バックアップとリセット · テーマ · 言語.
Groups: デバイス · Wi-Fi · 速度と遅延 · ネットワーク · セキュリティ · VPN · システム · 詳細設定.
A text that names a page uses this name in 「」: 「ポート転送」ページ.

`*.keywords`: space-separated Japanese words a user would type (both 遅延 and
レイテンシ where both are common). Don't repeat the English words.
