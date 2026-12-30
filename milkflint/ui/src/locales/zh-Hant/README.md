# Traditional Chinese (zh-Hant) translation guide

Use Traditional Chinese with Taiwanese networking terminology. A browser set to
zh-TW, zh-HK or zh-MO normally selects this catalog. An explicit script takes
precedence over the region. LuCI uses the language code `zh_tw`.

## Writing for a router owner

- Use short, direct instructions such as 「選擇頻段」 and 「請先儲存設定」.
  Omit the subject when clear. Use 您 when addressing the reader.
- Distinguish this router (這台路由器), the device showing the page (這台裝置)
  and other devices (其他裝置). For access rules, name both ends and say which
  one can start a connection.
- Use verbs on buttons (儲存、套用、取消、重新啟動) and states on badges
  (已開啟、已關閉、已連線、未連線). Refer to pages and controls with their
  exact displayed names inside 「」.
- Write a complete sentence for each instruction. Use Chinese punctuation,
  spaces around Latin terms and numbers, and a suitable counter for each noun.
  The only plural category is `other`, as in `{count, plural, other {# 台裝置}}`.
  Preserve any explicit number branches in the English message.

## Terms used in MilkFlint

| English                  | 繁體中文                |
| ------------------------ | ----------------------- |
| Traffic map              | 流量地圖                |
| Smart Queue              | 智慧型佇列              |
| Network / subnet         | 網路 / 子網路           |
| Router / access point    | 路由器 / 存取點         |
| Device / client          | 裝置 / 用戶端           |
| Address / port           | 位址 / 連接埠           |
| Band / channel           | 頻段 / 頻道             |
| Bandwidth / latency      | 頻寬 / 延遲             |
| Packet / frame           | 封包 / 訊框             |
| Download / upload        | 下載 / 上傳             |
| Firmware / package       | 韌體 / 套件             |
| Server / gateway         | 伺服器 / 閘道           |
| VPN tunnel / kill switch | VPN 通道 / VPN 斷線保護 |
| Exit node                | 出口節點                |

Keep `tailnet` for the private Tailscale network. Distinguish direct internet
access (直接上網) from a disconnected network (網路中斷). Preserve protocol
names, configuration fields, file paths and DDNS placeholders exactly.
