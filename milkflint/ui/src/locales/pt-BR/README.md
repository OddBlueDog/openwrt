# Brazilian Portuguese (pt-BR): the translators' guide

Write as a well-made Brazilian consumer app does (Android, iOS, Windows, TP-Link/ASUS in pt-BR). LuCI's
`po/pt_BR` is the reference for technical terms, but not for its stiffness: say it plainly.

## Register and voice

- Address the reader as **você**, and leave it out where Portuguese can (most of the time). Prefer the
  article to `seu/sua` ("a senha", not "a sua senha"). Don't add "Por favor". Keep the English's brevity.
- **Buttons, menu items, switch labels**: infinitive. `Salvar`, `Cancelar`, `Desativar o Wi-Fi`.
  A confirmation title is a question in the infinitive: "Desativar o Wi-Fi?".
- **Instructions** in hints and messages: imperative with você. "Escolha um canal", "Salve para usar".
- **Headings, labels, page and card titles**: noun phrases ("Largura do canal").
- **States** agree in gender and number: "Ativado/Desativado" (o Wi-Fi), "Ativada/Desativada" (a rede).
  Turn on/off = `ativar/desativar` everywhere (Wi-Fi, a band, a feature); `ligar/desligar` only for
  the router's power. "When you save" = "ao salvar". "This one too if it's on Wi-Fi" = "inclusive
  este, se estiver no Wi-Fi".
- **Errors**: "Não foi possível carregar as configurações." Validation: "Use de 1 a 32 caracteres."

## Typography

- Quotes “ ”, inner ‘ ’. Apostrophe ’ (rare in Portuguese). No space before `: ; ! ?`. Keep `…`.
- Sentence case: only the first word and proper names take capitals ("Redes e rádios"). Language,
  weekday and month names are lower case in prose ("inglês").
- Decimal comma in numbers written in prose: **2,4 GHz** (the code formats `{x, number}` that way too).
  Ranges "de 1 a 32", "canais 36–64". Units after a space ("5 ms", "20 MHz"), but "100%". Units as in
  `units.json`: B, KB, MB, GB; bit/s, kbit/s, Mbit/s; s, min, h, ms.

## Plurals

Give `one` and `other`; leave out CLDR's optional `many`. **`one` covers 0 and 1 (and 1,5).** Where a
count can be 0 and the singular reads wrong ("0 dispositivo"), add `=0 {nenhum dispositivo}`.

## Glossary

| English                       | pt-BR                                 | English                     | pt-BR                                                      |
| ----------------------------- | ------------------------------------- | --------------------------- | ---------------------------------------------------------- |
| Wi-Fi / wireless              | Wi-Fi (o) / sem fio                   | bufferbloat                 | bufferbloat (latência sob carga)                           |
| router                        | roteador                              | Smart Queue                 | Smart Queue (a name, masc.: o Smart Queue)                 |
| network / network name (SSID) | rede / nome da rede (SSID)            | queue                       | fila                                                       |
| password; admin password      | senha; senha de administrador         | signal / interference       | sinal / interferência                                      |
| band                          | banda (a banda de 5 GHz)              | radar check                 | verificação de radar                                       |
| channel / primary channel     | canal / canal principal               | radar scan (the page's)     | varredura de radar                                         |
| channel width                 | largura do canal                      | backup / restore            | backup (o) / restaurar                                     |
| device                        | dispositivo                           | upgrade / firmware          | atualizar, atualização / firmware (o)                      |
| client                        | dispositivo ("cliente DHCP/VPN" only) | reboot, restart             | reiniciar, reinicialização                                 |
| access point                  | ponto de acesso                       | log; logged                 | registro; registrado                                       |
| guest network                 | rede de convidados                    | settings                    | configurações                                              |
| internet                      | internet (lower case in prose)        | save / apply                | salvar / aplicar                                           |
| provider (ISP)                | provedor (de internet)                | discard / cancel            | descartar / cancelar                                       |
| firewall                      | firewall (o)                          | on, enabled / off, disabled | ativado / desativado                                       |
| port forward(ing)             | redirecionamento de portas            | automatic, Auto             | automático, Automático                                     |
| forward (between zones)       | encaminhar, encaminhamento            | default / custom            | padrão / personalizado                                     |
| rule / zone                   | regra / zona                          | advanced                    | avançado                                                   |
| masquerading                  | mascaramento (NAT)                    | allow / block               | permitir / bloquear                                        |
| DNS / DNS server              | DNS (o) / servidor DNS                | allowlist / blocklist       | lista de permissões / lista de bloqueio                    |
| VPN                           | VPN (a)                               | feed (banIP)                | lista; custom feed file = arquivo de listas personalizadas |
| latency                       | latência                              | address / port              | endereço / porta                                           |
| bandwidth                     | largura de banda                      | connection; a device's link | conexão                                                    |
| throughput                    | taxa de transferência                 | traffic / packet / flow     | tráfego / pacote / fluxo                                   |
| speed                         | velocidade                            | flow offloading             | aceleração de fluxos                                       |
| upload / download (noun)      | upload / download (o)                 | hardware offloading         | aceleração por hardware                                    |
| upload / download (verb)      | enviar / baixar                       | airtime / the air           | tempo de transmissão / o canal                             |
| Down / Up (short labels)      | Download / Upload                     | transmit power              | potência de transmissão                                    |
| join (a network)              | conectar-se                           | encryption / cipher         | criptografia / cifra                                       |
| disconnect / drop             | desconectar / cair                    | country / time zone         | país / fuso horário                                        |
| sign in / log out             | entrar / sair                         | schedule; scheduled         | agendamento; agendado                                      |
| line (internet)               | conexão                               | scan (for networks)         | buscar, busca                                              |

More terms: delete **excluir** (a firewall "exclude" condition = **exceto**) · shape, shaping **limitar,
limitação** · share (of speed/air) **parcela** · CAKE tin **faixa** · multi-queue **multifila** · frame
**quadro** · chain (nftables) **cadeia** · hits **ocorrências** · overhead **overhead** · off limits
**fora de uso** · burst **rajada** · (TWT) schedule / agreement **agenda / acordo**.

Placeholders that hold a noun phrase (`zone.phrase.*`: "a internet", "o roteador", "sua rede
doméstica"; `{where}`/`{channels}` in wifi: "canal 36", "canais 52–64") carry their own article or none.
Never put de/em/a/por right before them ("de {from}" would give "de a internet"): make them subject or
object, put them after para/com/até, or use a colon or parentheses ("Radar detectado ({where})").

## Page names (menu.json `page.*.title`)

Home **Início** · Internet · DNS · Operating mode **Modo de operação** · Networks & radios **Redes e
rádios** · Guest Wi-Fi **Wi-Fi para convidados** · Nearby networks **Redes próximas** · Radar scan
**Varredura de radar** · All devices **Todos os dispositivos** · Device control **Controle de
dispositivos** · LAN · IPv6 · Remote access **Acesso remoto** · Send through a VPN **Enviar por uma VPN** ·
Network quality **Qualidade da rede** · Test bench **Bancada de testes** · Data usage **Uso de dados** ·
Smart Queue · Performance tuning **Ajuste de desempenho** · Wi-Fi driver **Driver de Wi-Fi** · Firewall ·
Port forwards **Redirecionamento de portas** · AdGuard Home · banIP · UPnP · About this router **Sobre
este roteador** · Router access **Acesso ao roteador** · HTTPS · Upgrade **Atualização** · Name & time
**Nome e hora** · Scheduled tasks **Tarefas agendadas** · Logs **Registros** · Backup & reset **Backup e
redefinição** · Themes **Temas** · Language **Idioma**.

Menu groups: Dispositivos · Wi-Fi · Velocidade e latência · Rede · Segurança · VPN · Sistema · Avançado.
Name a page as above, capitalised: "na página Redes e rádios".

Common phrases: More settings **Mais configurações** · Show all / fewer **Mostrar tudo / menos** ·
Loading… **Carregando…** · Reading… **Lendo…** · Unknown **Desconhecido** · Not set **Não definido** ·
Try again **Tentar novamente**.
