# French (`fr`) translation guide

Read this whole page before translating. When a term is listed here, use it,
in every namespace, even where another word would also do.

## Register and tone

- Address the reader as **vous**. Plain, friendly and short: a well-made French
  consumer app, not a technical manual. Don't translate word for word.
- Instructions: imperative with vous (« Saisissez… », « Choisissez… », « Redémarrez le routeur. »).
- Buttons and menu actions: infinitive (« Enregistrer », « Ajouter un appareil », « Réessayer »).
- Titles and labels: noun phrases, no full stop (« Mot de passe administrateur »).
- Don't gender the reader: no « connecté(e) ». Rephrase instead
  (« You’ve signed out. » → « Déconnexion effectuée. »).

## Typography

- Apostrophe: always ’ (U+2019), never '. A straight ' next to `{` or `}` breaks ICU.
- Quotation marks: « » with a no-break space (U+00A0) inside: `« {name} »`.
  Inner quotes: “ ”. Where the English has “ ”, use « ».
- U+00A0 before `: ; ! ?` and before `%` (`90 %`). None before `, . … )`.
- U+00A0 between a number and its unit (`5 GHz`, `{value} Mo`, `20 ms`).
- Decimal comma in numbers written in the text (`2,4 GHz`, `1,5 s`), U+00A0 as
  the thousands separator (`10 000`). Never change numbers in code, commands,
  addresses, example values or anything the user types.
- Ellipsis: the single character … as in English, no space before it.
- Capitals: sentence case everywhere (titles, buttons, labels): only the first
  word and proper nouns (« Redirections de ports », « Wi-Fi invité »). Days,
  months and language names are lower case in running text. No capital after `:`.
- Abbreviations: s, min, h, ms, j (jour). "e.g." → « par ex. », "etc." stays « etc. ».

## Grammar

- Plural forms: `one` and `other`. In French `one` covers 0 and 1, so
  `{n, plural, one {# appareil} other {# appareils}}` gives « 0 appareil », which is right.
- Genders: le Wi-Fi, le DNS, le VPN, le NAT, le CPU, le pare-feu, Smart Queue (m.);
  la radio, la bande, la zone, la règle, la file d’attente, l’interface, l’adresse IP (f.).
- « Internet » takes a capital and no article: « sur Internet », « à Internet », « depuis Internet ».
- Before a `{placeholder}`, don't elide: write « de {name} », « le réseau {ssid} »,
  never « d’{name} » or « l’{name} » (the value may start with a consonant).
  Avoid putting an article that must agree with a placeholder; rephrase around it.

## Glossary

| English                                               | French                                                                                                       |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| Wi-Fi · router · network                              | Wi-Fi (m.) · routeur · réseau (pl. réseaux)                                                                  |
| network name (SSID) · password · admin password       | nom du réseau (SSID) · mot de passe · mot de passe administrateur                                            |
| band · channel · channel width                        | bande (la bande 5 GHz) · canal (pl. canaux) · largeur de canal                                               |
| radio · transmit power · country                      | radio (f.) · puissance d’émission · pays                                                                     |
| device · client                                       | appareil · client only for a VPN/DHCP/Wi-Fi client in a technical sense, otherwise appareil                  |
| access point · guest network · Guest Wi-Fi            | point d’accès · réseau invité · Wi-Fi invité                                                                 |
| internet · provider (ISP) · your line                 | Internet · fournisseur d’accès (FAI in tight labels) · ligne                                                 |
| firewall · rule · zone                                | pare-feu · règle · zone                                                                                      |
| port forward(ing) · forwarding (between zones)        | redirection de port (pl. redirections de ports) · transfert                                                  |
| accept · drop · reject (firewall actions)             | accepter · ignorer · rejeter                                                                                 |
| masquerading · NAT                                    | masquage (NAT) · NAT (m.)                                                                                    |
| DNS · DNS server · VPN                                | DNS (m.) · serveur DNS · VPN (m.)                                                                            |
| latency · jitter · packet loss · ping                 | latence · gigue · perte de paquets · ping                                                                    |
| bandwidth · throughput, speed                         | bande passante · débit (speed test = test de débit)                                                          |
| download · upload (noun / verb)                       | téléchargement / télécharger · envoi / envoyer                                                               |
| download · upload (speed, direction)                  | débit descendant · débit montant; alone « Descendant » · « Montant »                                         |
| bufferbloat                                           | bufferbloat (m.), keep it                                                                                    |
| Smart Queue                                           | Smart Queue, a feature name: kept, masc., no article (« Activez Smart Queue », « la limite de Smart Queue ») |
| queue · shape (traffic) · shaped rate                 | file d’attente (short: file) · réguler · débit régulé                                                        |
| tin (CAKE) · overhead · mark (DSCP/ECN)               | classe · surdébit (par paquet) · marquage / marquer                                                          |
| flow · flow offloading · packet steering              | flux · déchargement des flux (logiciel / matériel) · répartition des paquets                                 |
| packet · frame · core · CPU                           | paquet · trame · cœur · CPU (m., unchanged)                                                                  |
| signal · interference · radar · scan                  | signal · interférences (pl.) · radar · analyse / analyser                                                    |
| airtime · airtime fairness · spatial reuse            | temps d’antenne · équité du temps d’antenne · réutilisation spatiale                                         |
| feed (banIP) · allowlist · blocklist                  | flux · liste d’autorisation · liste de blocage                                                               |
| block · ban · hits                                    | bloquer · bloquer (« banni » only for banIP’s own ban sets) · correspondances                                |
| set (nftables) · chain                                | ensemble · chaîne                                                                                            |
| lease (DHCP) · subnet · bridge · gateway              | bail (pl. baux) · sous-réseau · pont · passerelle                                                            |
| backup · restore · factory reset                      | sauvegarde / sauvegarder · restaurer · réinitialisation (paramètres d’usine)                                 |
| upgrade · firmware                                    | mise à jour / mettre à jour · micrologiciel                                                                  |
| reboot, restart · reload (a page) · reload (a driver) | redémarrer, redémarrage · actualiser · recharger                                                             |
| log · settings · advanced                             | journal (pl. journaux) · paramètres · avancé                                                                 |
| save · apply · Save & apply                           | enregistrer (« sauvegarder » only for backups) · appliquer · Enregistrer et appliquer                        |
| discard · cancel · close                              | abandonner · annuler · fermer                                                                                |
| on, enabled · off, disabled · turn on / off           | activé · désactivé · activer / désactiver (agree: « la radio est désactivée »)                               |
| automatic · sign in · sign out                        | automatique · se connecter · se déconnecter                                                                  |

## Page names (menu.json)

Accueil · Internet · DNS · Mode de fonctionnement · Réseaux et radios · Wi-Fi invité ·
Réseaux à proximité · Analyse radar · Tous les appareils · Contrôle des appareils ·
Réseau local (LAN) · IPv6 · Accès à distance · Passer par un VPN · Qualité du réseau ·
Banc d’essai · Consommation de données · Smart Queue · Réglage des performances ·
Pilote Wi-Fi · Pare-feu · Redirections de ports · AdGuard Home · banIP · UPnP ·
À propos du routeur · Accès au routeur · HTTPS · Mise à jour · Nom et heure ·
Tâches planifiées · Journaux · Sauvegarde et réinitialisation · Thèmes · Langue.

Menu groups: Appareils · Wi-Fi · Débit et latence · Réseau · Sécurité · VPN · Système · Avancé.
Refer to a page by its French name in « » only where the English quotes it; a
`<link>…</link>` around a page name holds the French name (« la page <link>Mode de fonctionnement</link> »).

## Shared phrases and small decisions (added while translating)

- firewall `zone.phrase.*` (also used by port-forwards) are noun phrases with their
  article: « le routeur », « Internet », « votre réseau domestique », « n’importe où »,
  « la zone « {name} » ». Build around them with « depuis {from} », « vers {to} », « sur {to} »
  (no « de {x} » / « à {x} », which would need « du » / « au »). Zone « Home network » = « Réseau domestique ».
- Status badges and switch states on their own: « Activé » / « Désactivé » (masc., generic);
  agree when the subject is in the sentence. A switch’s aria-label: « Activer {name} ».
- Common short texts: Delete = Supprimer · Edit = Modifier · Add = Ajouter · Remove = Retirer ·
  Copy = Copier · Show = Afficher · Hits (column) = Correspondances · Defaults = Valeurs par défaut ·
  "e.g." = « par ex. » · "Empty: any." = « Vide : n’importe lequel. » · session ended = « Votre session a expiré. »
- Sign-in page title « Connexion », button « Se connecter »; « Log out » = « Se déconnecter ».
- Rule names, example values and fw4/UCI keywords the user types stay in English
  (« Allow-WireGuard », « 10/second », « echo-request », « tcp, udp »).
- Bands in a sentence: « le Wi-Fi {bands} », « la bande {bands} » / « les bandes {bands} ».
- Traffic as a subject: « le trafic descendant / montant » (« Le trafic descendant n’est pas régulé »).
  Queue drops = « abandonnés »; banIP’s drops (blocked connections) = « blocages »; floods = « flood SYN » (m.).
- CAKE tins: Bulk = Arrière-plan · Best effort = Standard · Video = Vidéo · Voice = Voix. Multi-queue = « files multiples » (« CAKE à files multiples »).
- "X’s default" = « par défaut dans X » or « la valeur par défaut de X ». MiB = Mio. Mail/email = « e-mail ».
- banIP: what the UI calls a list is « liste » (f.); « flux » only where the English says feed (« fichier de flux personnalisés »).
