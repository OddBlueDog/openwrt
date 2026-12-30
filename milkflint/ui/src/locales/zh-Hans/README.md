# Simplified Chinese (zh-Hans) translation guide

Mainland Simplified Chinese, as in a well-made consumer router app. LuCI's `po/zh_Hans` is the base; where it is stiff, follow what phones and Chinese router apps say.

## Register and tone

- Neutral and plain. No pronoun when the sentence works without one; 您 only where one is needed (您的设备), never 你. Don't echo every "you"/"your". "This device" (the one showing the page) is 当前设备; "the router" is 路由器.
- Buttons and actions: verb (+ object), short, no 请, no full stop: 保存、关闭 Wi-Fi、添加列表.
- Labels and headings: noun phrases, no full stop; a label ending in a colon gets "：". In headings "your" drops, or becomes 我的 for the user's own collections (Your lists → 我的列表).
- Hints and messages: full sentences ending in 。, plain imperatives (先保存，再开启). 请 at most once, only in an error or warning asking the user to act (请重启路由器后重试).
- States: 已开启/已关闭, 已连接; "-ing…" is 正在… with the English's single `…` (正在保存…).

## Punctuation and spacing

- Full-width ，。：；？！（） and “ ” quotes (‘ ’ inside them) in Chinese text; brackets are full-width even around Latin: （DHCP）, （{error}）. No apostrophes; possessives become 的.
- One space between Chinese and Latin letters, digits or a placeholder: 5 GHz 频段, 共 {n} 台设备, 打开 LuCI. No space next to full-width punctuation (“SSID”。, ：{name}) and none before %.
- A placeholder holding Chinese text (a translated label, a language or page name) takes no space: 当前为{name}. Device names, addresses, numbers, codes and English take spaces.
- Tags follow the same spacing by their visible words. A UI element named in a sentence goes in “ ” (点击“保存”); link text in `<link>…</link>` needs no quotes.
- The English's explanatory colon becomes "：", or "，" or a new sentence when more natural; semicolons "；". Ranges keep the en dash, no spaces (1–32, {first}–{last}). Keep `·` separators with their spaces. Latin names keep their case (MilkFlint, banIP).

## Numbers, units, plurals

- Units as in `units.json` (B, KB, MB, GB, TB; bit/s … Gbit/s) and dB, dBm, MHz, GHz, mW, ms, with a space after the number. Seconds, minutes, hours, days are Chinese: {n} 秒, {n} 分钟, {n} 小时, {n} 天.
- Quantities are digits with a measure word: devices 台; networks, lists, ports, zones 个; rules, entries, records, log lines 条; times 次. "About a minute" → 约 1 分钟.
- Plurals: only `other`: `{n, plural, other {# 台设备}}`; keep `=0` only if the English has it. Where `one` and `other` differ (it/them, "one of them"), write one wording right for both (所在频段的设备).

## Glossary

| English                       | 中文                                    | English                              | 中文                              |
| ----------------------------- | --------------------------------------- | ------------------------------------ | --------------------------------- |
| Wi-Fi                         | Wi-Fi (Wi-Fi 名称, 访客 Wi-Fi)          | wireless (adjective)                 | 无线                              |
| router / network              | 路由器 / 网络                           | device / client                      | 设备 / 客户端                     |
| network name (SSID)           | Wi-Fi 名称; SSID in technical text      | password                             | 密码 (admin password: 管理员密码) |
| band / radio                  | 频段 (2.4 GHz 频段) / 射频              | channel / channel width              | 信道 (primary: 主信道) / 信道宽度 |
| access point                  | 接入点（AP）; AP mode: 接入点模式       | guest network                        | 访客网络                          |
| internet                      | 互联网; to use the internet: 上网       | provider (ISP)                       | 运营商; VPN/DNS provider: 服务商  |
| modem                         | 光猫                                    | Ethernet port / cable                | 网口 / 网线 (port number: 端口)   |
| firewall / rule / zone        | 防火墙 / 规则 / 区域                    | port forwarding                      | 端口转发                          |
| home network (zone)           | 家庭网络                                | remote access                        | 远程访问                          |
| DNS / VPN                     | DNS / VPN (encrypted DNS: 加密 DNS)     | latency / jitter / loss              | 延迟 / 抖动 / 丢包                |
| bandwidth / throughput        | 带宽 / 吞吐量                           | speed / rate / speed test            | 速度 / 速率 / 测速                |
| upload / download             | 上传 / 下载 (a direction: 上行 / 下行)  | line (internet line)                 | 线路                              |
| bufferbloat                   | 缓冲区膨胀                              | Smart Queue / queue                  | 智能队列 / 队列                   |
| shaping / shaped              | 整形 / 整形后                           | traffic / connection                 | 流量 / 连接                       |
| signal / noise / interference | 信号 (strength: 信号强度) / 噪声 / 干扰 | radar                                | 雷达                              |
| radar check (CAC)             | 雷达检测                                | radar channels (DFS)                 | 雷达信道（DFS）                   |
| transmit power / beamforming  | 发射功率 / 波束成形                     | airtime / airtime fairness           | 空口时间 / 空口时间公平           |
| packet / frame / flow         | 数据包 / 帧 / 数据流                    | offloading                           | 卸载 (flow offloading: 流量卸载)  |
| block / allow                 | 拦截 (a device: 禁止上网) / 允许        | drop / reject                        | 丢弃 / 拒绝                       |
| blocklist / allowlist         | 黑名单 / 白名单                         | list (banIP) / feed / protection     | 列表 / 列表源 / 防护              |
| backup / restore              | 备份 / 恢复                             | factory reset                        | 恢复出厂设置                      |
| upgrade / firmware (image)    | 升级 / 固件（镜像）                     | update (lists, packages)             | 更新                              |
| reboot / restart              | 重启                                    | log / settings                       | 日志 / 设置                       |
| save / apply / save & apply   | 保存 / 应用 / 保存并应用                | discard / cancel / close             | 放弃更改 / 取消 / 关闭            |
| reload / try again            | 重新加载 / 重试                         | automatic, Auto                      | 自动                              |
| turn on / off; on / off       | 开启 / 关闭; 已开启 / 已关闭            | enable / disable; enabled / disabled | 启用 / 禁用; 已启用 / 已禁用      |
| default / custom / advanced   | 默认 / 自定义 / 高级                    | sign in / sign out                   | 登录 / 退出登录                   |
| address / hostname / lease    | 地址 / 主机名 / 租约                    | gateway / prefix / subnet            | 网关 / 前缀 / 子网                |

More terms, as used in wifi, sqm and firewall (inline lists to keep this short): join a network 连接 (rejoin 重新连接) · QR code 二维码 · SNR 信噪比 · power save 省电 · link (radio) 链路 · share (of airtime) 份额 · policy 策略 · TWT agreement 协议 · More settings 更多设置 · packet steering 数据包分流 · queue delay 排队延迟 · latency target 延迟目标 · CAKE tin 档位 (Bulk 后台, Best effort 尽力而为, Video 视频, Voice 语音) · ACK filter ACK 过滤 · overhead 开销 · link layer 链路层 · multi-queue 多队列 · input / output / forward 入站 / 出站 / 转发 · masquerading 地址伪装 (short label 伪装) · traffic rule 通信规则 · source / destination 源 / 目标 · hits 命中 · action 动作 · match 匹配 · to let through 放行. Firewall verbs: Allow 允许, Block 拦截, Silently block 静默拦截.

banIP terms: network meaning an address range 网段 · nft set 集合 · catalogue 目录 · custom feed file 自定义列表源文件 · your own feeds 自定义列表源 · in / out / both 入站 / 出站 / 双向 · Always allow 始终允许 · Unblock 解除拦截 · false positive 误报 · registry (RIR) 注册机构 · token 令牌 · flood 洪水攻击 · open connections 现有连接 · your blocklist / allowlist 我的黑名单 / 我的白名单 · counts shown to people say 拦截 (拦截 12 次), 丢弃 stays for the drop action · "x of y" counts 3/12 · a setting's place: （“高级”中的“下载”）.

## Page names (`menu.json`)

| English           | 中文       | English            | 中文       | English                                     | 中文          |
| ----------------- | ---------- | ------------------ | ---------- | ------------------------------------------- | ------------- |
| Home              | 首页       | Internet           | 互联网     | Operating mode                              | 工作模式      |
| Networks & radios | 网络与射频 | Guest Wi-Fi        | 访客 Wi-Fi | Nearby networks                             | 附近的网络    |
| Radar scan        | 雷达扫描   | All devices        | 所有设备   | Device control                              | 设备管控      |
| LAN               | 局域网     | Remote access      | 远程访问   | Send through a VPN                          | 通过 VPN 上网 |
| Network quality   | 网络质量   | Test bench         | 测试台     | Data usage                                  | 流量统计      |
| Smart Queue       | 智能队列   | Performance tuning | 性能调优   | Wi-Fi driver                                | Wi-Fi 驱动    |
| Firewall          | 防火墙     | Port forwards      | 端口转发   | About this router                           | 关于路由器    |
| Router access     | 路由器访问 | Upgrade            | 固件升级   | Name & time                                 | 名称与时间    |
| Scheduled tasks   | 计划任务   | Logs               | 日志       | Backup & reset                              | 备份与重置    |
| Themes            | 主题       | Language           | 语言       | DNS, IPv6, AdGuard Home, banIP, UPnP, HTTPS | unchanged     |

Menu groups: Devices 设备, Wi-Fi, Speed & latency 速度与延迟, Network 网络, Security 安全, VPN, System 系统, Advanced 高级. A page named in a sentence uses these names: 在“路由器访问”页面, or `<link>路由器访问</link>页面`.
