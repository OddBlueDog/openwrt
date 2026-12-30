# Spanish (Spain), `es`: the translators' guide

Spain's Spanish: ordenador, móvil, «test de velocidad»; not Latin American forms (computadora, celular, enrutador). Read the brief first; where this guide decides something, follow it.

## Register and voice

- Address the reader as **tú** (tu, tus, te), never usted. LuCI uses usted; we don't.
- **Buttons, menu actions and switch labels: infinitive.** «Guardar», «Desactivar el Wi-Fi», «Añadir regla», «Mostrar contraseña». A confirmation title is an infinitive question: «¿Desactivar el Wi-Fi?».
- **Instructions inside sentences: tú imperative.** «Elige un canal y guarda.» «Actívalo y guarda.»
- Field hints: short statements («De 8 a 63 caracteres.»), or imperative when they tell the reader to act.
- Status words agree with what they describe: «Activada/Desactivada» for la red, la banda, la radio; masculine («Activado», «Desactivado») when the thing is masculine or unclear.
- Plain and short, like the English. Prefer active verbs or «se» («se guarda») to «ser + participio». No «por favor» in instructions.

## Typography

- Always the opening marks: «¿…?», «¡…!».
- Quotes: comillas angulares «…»; inside them, “…”. Every English “…” becomes «…». Spanish has no apostrophe: «it’s» simply goes away.
- No space before `: ; ? !`. After a colon, carry on in lower case.
- Numbers written in the text take the decimal comma: «2,4 GHz», «1,5». Never change a placeholder.
- A space before a unit and before % in literal text: «20 MHz», «54 Mbit/s», «30 s», «90 %» (Intl prints `{percent}` the same way).
- Times on the 24-hour clock («22:00»). Days and months in lower case. Ranges in sentences as words: «de 1 a 32 caracteres», «del 1 al 100 %»; a bare range like `{first}–{last}` keeps the en dash.
- Lists without a serial comma: «a, b y c» (y → e before i-/hi-; o → u before o-/ho-).
- **Sentence case** for titles, headings, buttons and labels: only the first word and proper names get a capital («Configuración avanzada», «Wi-Fi de invitados»).
- «internet» is lower case in running text; capital only at the start of a sentence and as the page name «Internet».
- A page named in a sentence: its title as below, no quotes: «en la página Registros», «en Acceso al router, dentro de Seguridad».
- Keep `…` for «in progress» texts with no space before it: «Guardando…».

## Glossary

Wi-Fi and radio

- Wi-Fi → **Wi-Fi** (masculine: «el Wi-Fi»; a network is «la red Wi-Fi») · network → **red** · network name (SSID) → **nombre de la red** (SSID) · password → **contraseña**
- band → **banda** («la banda de 5 GHz») · channel → **canal** · primary channel → **canal principal** · channel width → **ancho de canal**
- radio → **radio** (feminine: «la radio») · transmit power → **potencia de transmisión** · signal → **señal** · noise → **ruido** · interference → **interferencias**
- radar → **radar** · radar check (DFS) → **comprobación de radar** · radar scan → **escaneo de radar** · airtime → **tiempo de emisión** («el aire» where English says «the air»)
- join a network → **conectarse a** · access point → **punto de acceso** · guest network → **red de invitados** · hidden → **oculta** · Wi-Fi mode → **modo Wi-Fi** · driver → **controlador**
- beamforming, MU-MIMO, OFDMA, TWT, DFS, SNR, WPA2/WPA3 → unchanged

Devices and the internet

- router → **router** (el router, los routers; never «enrutador») · device → **dispositivo** · client → **cliente** (only where English says client)
- internet → **internet** · provider / ISP → **operador** («tu operador»); a VPN provider is a **proveedor de VPN** · line (the internet connection) → **línea**
- home network → **red de casa** · address → **dirección** (dirección IP, dirección MAC) · port → **puerto** · cable → **cable** · VPN → **VPN** (feminine: «la VPN»)

Security and firewall

- firewall → **cortafuegos** · rule → **regla** · zone → **zona** · port forwarding / a port forward → **reenvío de puertos** / **un reenvío** · open a port → **abrir un puerto**
- allow → **permitir** · block → **bloquear** · silently block (drop) → **bloquear en silencio** · allowlist → **lista de permitidos** · blocklist → **lista de bloqueo** · feed (banIP) → **lista**

Speed and queues

- latency → **latencia** · jitter → **jitter** · packet loss → **pérdida de paquetes** · bandwidth → **ancho de banda** · throughput, speed → **velocidad** (caudal only where both appear)
- upload → **subida** (verb «subir») · download → **descarga** (verb «descargar») · bufferbloat → **bufferbloat** (gloss once as «latencia bajo carga» if needed) · speed test → **test de velocidad**
- Smart Queue → **Smart Queue** (a feature name: no article, masculine: «Smart Queue está activado», «Activar Smart Queue») · queue → **cola** · flow → **flujo**
- shape / shaping / shaped → **limitar / limitación / limitado** («limita el tráfico justo por debajo de la velocidad de tu línea»)
- flow offloading → **aceleración de flujos** (por software / por hardware); an offloaded connection → **conexión acelerada**. Not LuCI's «descarga de flujo»: it clashes with descarga = download.
- packet steering → **reparto de paquetes** (RPS) · CPU core → **núcleo**

System and actions

- backup → **copia de seguridad** · restore → **restaurar** · reset (factory) → **restablecer** (los valores de fábrica) · upgrade → **actualizar / actualización** · firmware → **firmware** · flash an image → **instalar**
- reboot, restart → **reiniciar** · log → **registro** · settings → **ajustes** (not «configuración», except «set up» → «configurar»)
- save → **Guardar** · apply → **Aplicar** · Save & apply → **Guardar y aplicar** · discard → **Descartar** · cancel → **Cancelar** · revert (unsaved changes) → **Deshacer** · delete → **Eliminar** · remove → **Quitar** · add → **Añadir** · edit → **Editar**
- on / enabled → **activado** · off / disabled → **desactivado** · turn on / off → **activar / desactivar** · automatic, Auto → **automático, Automático** · default → **predeterminado** («valor predeterminado»; «de OpenWrt» for «OpenWrt’s default»)
- admin password → **contraseña de administrador** · sign in / log in → **iniciar sesión** · sign out / log out → **cerrar sesión** · advanced → **avanzado** («Opciones avanzadas») · More settings → **Más ajustes**

More terms (added while translating; use them too)

- gateway → **puerta de enlace** · kernel → **kernel** · frame → **trama** · CPU → **CPU** (fem.) · smart home → **hogar inteligente** · game console → **videoconsola** · Online (status) → **En línea**
- a band's Down / Up → **Descarga / Subida** · legacy (old standard) → **antiguo** · Not set → **Sin definir** · set elsewhere / outside this page → **definido en otro sitio / fuera de esta página** · Try again → **Reintentar**
- radar heard → **radar detectado** · listen for radar → **escuchar si hay radar** · channels off limits → **fuera de uso** (invariable, so it fits one channel or several)
- airtime share → **cuota** («una cuota reducida del aire») · held back → **retenido** · pacing / paced → **ritmo / regulado** · link (a device's) → **enlace** («enlace bueno», «enlace débil»)
- CAKE tin → **clase** (Segundo plano, Normal, Vídeo, Voz) · multi-queue → **multicola** · Fair share per device → **Reparto justo por dispositivo** · ACK filter → **filtro de ACK** · overhead → **sobrecarga** · latency target → **objetivo de latencia** · Smart Queue's Advanced sheet → **Opciones avanzadas**
- masquerading → **enmascaramiento** · zone forwarding → **reenvío entre zonas** · Input / Output / Forward → **Entrada / Salida / Reenvío** · Don't track → **Sin seguimiento** · SYN flood → **inundación SYN** · Defaults → **Valores predeterminados**
- zone phrases: the router → «el router» · anywhere → «cualquier sitio» · the internet → «internet» · your home network → «tu red de casa» · the VPN → «la VPN» · e.g. → «por ejemplo» (in a placeholder: «p. ej.,»)
- reach a site/address → **acceder a** · faces the internet → **da a internet** · both ways → **en ambos sentidos** · In / Out / Both → **Entrada / Salida / Ambas** · hits → **coincidencias** · stealth mode → **modo sigiloso**
- registry (RIR) → **registro regional** (not plain «registro» = log) · package feed → **repositorio de paquetes** · nftables set / chain → **conjunto / cadena** · X by default → «… de forma predeterminada»

## Page names (menu.json `page.*.title`)

Inicio · Internet · DNS · Modo de funcionamiento · Redes y radios · Wi-Fi de invitados · Redes cercanas · Escaneo de radar · Todos los dispositivos · Control de dispositivos · LAN · IPv6 · Acceso remoto · Enviar por una VPN · Calidad de la red · Banco de pruebas · Uso de datos · Smart Queue · Ajuste del rendimiento · Controlador Wi-Fi · Cortafuegos · Reenvío de puertos · AdGuard Home · banIP · UPnP · Acerca de este router · Acceso al router · HTTPS · Actualización · Nombre y hora · Tareas programadas · Registros · Copia de seguridad y restablecer · Temas · Idioma

Menu groups: Dispositivos · Wi-Fi · Velocidad y latencia · Red · Seguridad · VPN · Sistema · Avanzado

## Plurals

`one` and `other`. CLDR's `many` (whole millions) is left to `other`. Put `#` where Spanish puts the number: `{n, plural, one {# dispositivo} other {# dispositivos}}`.
