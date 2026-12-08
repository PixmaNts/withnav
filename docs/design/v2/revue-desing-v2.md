# Revue du design v2 — assistant personnel et WithNav

Dec 7, 2026 · @Maxime Pointet

## Verdict

Le design v2 est une bonne référence visuelle, mais ce n'est pas encore une référence de produit : il décrit l'assistant du 2 décembre, pas celui que la spec moteur, l'API et le code décrivent aujourd'hui. Trois problèmes passent avant tout le reste.

1. **v2 est en retard sur sa propre base de code.** Le brief dit à l'agent qu'il n'existe ni API, ni décisions, ni Telegram, ni web UI. Le worktree contient pourtant `crates/assistant/web` (150 fichiers suivis), `API.md`, la passerelle Telegram, l'appairage navigateur et une spec moteur qui redéfinit le vocabulaire et les écrans attendus. Sur les huit surfaces web de la spec moteur (§10.2), trois n'ont aucun écran dans v2 et deux ne sont couvertes qu'en partie.
2. **Le pont agent protège la dernière porte, pas les murs.** `data-agent-confirm` est posé sur huit actions. Un agent peut toujours envoyer un message au nom du Captain, répondre « Not now » à sa place, activer une version de workflow, modifier Settings ou invalider une mémoire, sans confirmation. Et il ne voit ni la navigation, ni les listes, ni le contenu.
3. **L'accessibilité échoue sur des points mesurés.** Focus perdu après chaque réponse, boutons de 32 px sur téléphone là où la spec en demande 44, orange « Couldn't check » sous 4,5:1 sur les quatre thèmes clairs, écran Memory qui se superpose à lui-même sous 1 140 px de large.

Ce qui tient : la hiérarchie de Today, le vocabulaire de la carte de décision, la carte de permission WithNav, le découpage des commandes composées, les jeux de données Worst case, et la règle « natif, puis composant éprouvé, jamais fait main ». Ces acquis sont listés en fin de document.

## Périmètre et méthode

La revue porte sur `docs/design/v2/` du worktree `feat/assistant`, pour les deux produits, au stade « référence à copier par l'agent de code ».

| Fait | Comment |
| --- | --- |
| Code lu | Tout `src/assistant`, `src/withnav`, `src/shell`, `src/agent`, les styles et `seg.tsx` (environ 5 000 lignes) |
| Specs lues | `ASSISTANT.md`, `v2/README.md`, `README.md`, `MEMORY.md`, `SETTINGS.md`, `INSTINCTFLOW.md`, `assistant-engine.md`, zooms 3 et 4, `crates/assistant/README.md`, `API.md` |
| Code existant comparé | `crates/assistant/web` et `webui/` (cartes de décision et de permission, composer, états d'erreur) |
| Prototype exécuté | `dist-single/index.html` dans Chrome sans interface : 102 captures, 17 écrans, bureau et téléphone, Demo, Worst case, Empty |
| Mesures | axe-core (WCAG 2.2 AA) sur chaque écran, contrastes calculés sur les 8 thèmes, tailles des cibles tactiles, ordre de focus, instantané du pont agent par écran |

Non vérifié : rendu sur un vrai téléphone, lecteur d'écran réel, WebMCP (`navigator.modelContext` absent du Chrome utilisé), `npm test` et `npm run typecheck` (non relancés). `docs/design/v2/` n'est pas suivi par git, et `dist-single/` est dans son `.gitignore` alors que le brief demande de l'ouvrir.

## v2 décrit un produit que le dépôt a déjà dépassé

v2 a été porté depuis le prototype `.dc.html` du 2 décembre (c'est écrit en tête de `model.ts`), pas depuis l'API ni depuis les applications existantes. Un agent qui suit le brief reconstruirait une couche mock et une troisième interface à côté de celle qui tourne.

| Ce que disent le brief et v2 | Ce que contient le worktree |
| --- | --- |
| « There is no HTTP API for the UI, no work items, decisions, reminders, general workflows, personas or Telegram adapter » (`ASSISTANT-BRIEF.md`, modifié le 6 déc.) | `crates/assistant/README.md` : store SQLite, API HTTP authentifiée, bot Telegram, quatre personas chacune dans son service, édition du workflow facture |
| « Ask the owner where the front end lives » | `crates/assistant/web` existe et est suivi par git : Today, Work, WorkDetail, Workflows, Studio, Team, Ask, `SessionGate`, mock server, tests |
| Vocabulaire figé : Work item, Decision, Reminder, mandate (« do not reopen ») | `assistant-engine.md`, section Vocabulary changes : kanban task, card ou question, scheduled event, rights |
| Stack : UI SDK, pas de Base UI ni de Sonner | L'application existante est sur Base UI et Sonner (la décision du 2 déc.) |
| « Every WithNav screen rebuilt » | `webui/` gère des états et des composants que v2 n'a pas (tableau plus bas) |

### Ce que v2 perd par rapport au code existant

| Produit | Présent dans le code | Dans v2 |
| --- | --- | --- |
| Assistant | `DecisionCard` : options désactivées pendant l'envoi, ligne d'erreur « That answer didn't reach the assistant. Try again. », titre conservé après la réponse | Ni envoi ni erreur ; la carte est remplacée par « Marked paid » sans le nom de la facture |
| Assistant | Squelettes de chargement et `isError` sur Today, Work, détail, Workflows, Studio | Aucun état de chargement ni d'erreur ; seulement Demo, Worst case, Empty |
| Assistant | `SessionGate` : lien d'appairage, lien expiré ou déjà utilisé, serveur hors ligne, session révoquée | Aucun écran |
| Assistant | Team : statut Telegram, dernier poll, `gap_at`, historique des envois | « connected », sans état dégradé |
| WithNav | `PermissionCard` : « Sending… », « Waiting for an answer in the parent conversation », « Cancelled: the turn stopped before an answer », « Expired: the session restarted », arguments tronqués par le serveur | Cinq états de revue seulement ; aucun de ceux-ci |
| WithNav | `SecretCard` (durée, portée, valeur jamais conservée) | Absent |
| WithNav | Composer : images jointes, arrêt de session, message mis en file, menu de commandes et de skills | Zone de texte, agent, modèle, Delegate, Send |
| WithNav | `SessionActions`, `WorkspaceActions`, `WideningDialog`, hôte MCP Apps, serveur injoignable | Absents |

### Décision à prendre avant toute ligne de code

Soit v2 est la cible visuelle vers laquelle migrer `crates/assistant/web`, et son README doit le dire, lister ce qu'il ne couvre pas et pointer `API.md` comme contrat. Soit v2 remplace l'application, et il faut y reporter d'abord les états ci-dessus. Dans les deux cas le brief est à réécrire : dans son état actuel il est faux sur l'existant.

## Utilisation agentique

Le pont donne à un agent des boutons sans le contexte pour les presser, et ne lui demande confirmation que pour huit actions alors que bien d'autres parlent ou décident à la place du propriétaire.

### Ce que l'agent voit, mesuré par écran

| Écran | Composants vus | Ce qui manque |
| --- | --- | --- |
| Assistant, Today | 8 (7 boutons, 1 switch) | La navigation, les titres de cartes, les lignes « The team is handling », la timeline, « Done recently » |
| Assistant, Work | 3, dont aucun work item | Impossible d'ouvrir un item |
| Assistant, Workflows | 1 : « Hide Telegram », un contrôle du prototype | Impossible d'ouvrir un workflow |
| Assistant, Work detail | 3 boutons | Les faits, le « Why », les preuves ; la tâche « Read this item's facts » a `steps: []` |
| WithNav, Session | 28 | Les liens « accept », « undo », « review », « open » du transcript |
| WithNav, Memory | 32 | La liste des items (boutons natifs) |

- **Cause.** Environ 40 % des boutons du code applicatif sont des `<button>` natifs (15 sites côté assistant, 28 côté WithNav), invisibles pour le pont. Le README affirme que chaque partie interactive est un composant de `components/ui/`. La règle 1 (natif d'abord) et la règle 2 (visible par les agents) se contredisent pour la navigation, les listes et les disclosures.
- **Pas de contenu.** L'instantané liste des contrôles. Un agent peut presser « Mark paid » mais ne peut lire ni le montant, ni l'échéance, ni la raison, sauf dans le libellé du bouton.
- **Pas d'URL.** Aucun routeur, aucun `href` : ni lien profond depuis Telegram vers un item, ni depuis une notification vers une carte. `webui/` a des routes hash, `crates/assistant/web` a `lib/router.ts`.
- **Le libellé sert d'identifiant.** Les tâches visent `ref: "Once — Run"`. Le libellé est `Once — ${call.title}` et le titre vaut Run, Write ou Edit : deux appels bash en attente donnent deux références identiques. `need-card.tsx` contient aussi `receipt R-1207` en dur. Il faut une référence stable (l'id de l'appel ou de la décision).

### Ce que le pont laisse passer sans confirmation

| Action | Pourquoi elle engage le propriétaire | État dans v2 |
| --- | --- | --- |
| WithNav : envoyer un message à Nav | Instinct et Metacognition jugent un appel d'après ce que le Captain a demandé ; `/remember` est actif immédiatement | Non marqué. La note de tâche dit « sending stays yours », mais après saisie par l'agent l'instantané affiche `Send [press]` sans confirmation |
| WithNav : Reject avec message | Le texte libre revient à Nav avec l'autorité du Captain | Non marqué |
| WithNav : répondre à la question de Nav (tokenizer) | C'est une décision du Captain | Non marqué |
| Assistant : « Not now », masquer une suggestion | Une réponse ferme la question partout, Telegram compris : le propriétaire ne la voit jamais. photo-sync reste en panne jusqu'à 18:00, l'offre expire | Non marqué (« refusing is always safe ») |
| Assistant : Activate, Revert d'une version | Change quand un rappel part, ou s'il part | Non marqué ; seule la case de grant l'est |
| Assistant : écrire au Coordinator | Instruction authentifiée du propriétaire ; `paid` marque une facture payée (`API.md`) | Non marqué |
| WithNav : Settings (scratch dirs, gateways, limite de subagents) | Un scratch dir autorise l'écriture sans demande ; une base URL décide où partent les prompts | Non marqué. La note dit « only with you watching », sans mécanisme |
| WithNav : mémoire (Edit, Invalidate, Pin, Change scope, « accept » dans le transcript) | La version est signée « by the Captain » ; invalider un pitfall retire un garde-fou | Seul Accept sur la page Memory est marqué |
| WithNav : Save d'un flow ou du pipeline, passage plan → build | `guard-mutations` décide quels appels passent | Non marqué |

### Limites de la confirmation elle-même

1. **Ce n'est pas une frontière.** Un agent qui pilote le navigateur par le DOM ou par captures clique le bouton, ou « Allow once », sans passer par le pont. Dans WithNav, Nav lui-même pourrait approuver sa propre carte. La règle doit vivre côté serveur : `Decision` porte `answered_via: web | telegram` mais aucun acteur. Il faut enregistrer qui a répondu (propriétaire, ou agent autorisé par le propriétaire à telle heure) et exiger, pour un grant ou un « Always », une preuve que la page ne peut pas produire seule.
2. **Les phrases sont vagues là où le risque est le plus haut.** `CONFIRM.grant` vaut « Grants a workflow a permission it never had » : ni le workflow, ni la permission, et la même phrase pour la corbeille et la suppression définitive. `CONFIRM.receipt` est identique pour les trois options. À l'inverse, la carte de permission (ligne de commande entière) et Accept mémoire (titre et portée) sont justes.
3. **Le grant est un booléen.** `chooseEdit` ne le remet pas à zéro. La spec moteur (§6.3) exige qu'une autorisation soit liée au changement exact affiché : lier le grant au hash du delta de permissions.
4. **`bridge.ts` n'a qu'une demande en attente.** Une seconde écrase la première, dont la promesse ne se résout jamais ; l'écouteur `abort` résout la demande courante, pas la sienne. Il faut une file, indexée par demande.
5. **Le dialogue ne nomme pas l'agent** et rien ne limite la fréquence des demandes.
6. **Rien n'est testé.** Le seul test est `model.test.ts`. `registerTools(agent, { allow: () => true })` suppose que le `allow` de `createAgent` s'applique aussi au chemin WebMCP.

### Règle proposée

Inverser le défaut. Classer chaque contrôle en trois familles : lire, agir de façon locale et réversible (filtres, navigation, ouverture), parler ou décider pour le propriétaire. La troisième demande confirmation par défaut, et la liste des exceptions est écrite, pas celle des protections. Exposer aussi le contenu (items, faits, preuves) en lecture.

## Accessibilité

v2 ne tient pas WCAG 2.2 AA : axe-core relève 66 occurrences de contraste insuffisant sur les seuls thèmes par défaut, toutes captures confondues, le focus est perdu après chaque réponse, et les boutons de réponse font 28 à 32 px sur téléphone.

### Contrastes, calculés sur les jetons des huit thèmes

Les trois thèmes sombres Moss, Tide et Ayu passent sur toutes les paires de texte. Les écarts sont sur les quatre thèmes clairs et sur Nord Dark. Seuil : 4,5:1 pour le texte, 3:1 pour les contours et le focus.

| Paire | Où | Moss L. | Tide L. | Ayu L. | Nord L. | Nord D. |
| --- | --- | --- | --- | --- | --- | --- |
| Orange sur fond | « couldn't check since… », 12 px | 4,06 | 4,25 | 4,21 | 4,34 | 4,39 |
| Orange sur orange 15 % | Pastilles « waiting », « bypass » | 3,39 | 3,51 | 3,48 | 3,60 | 3,52 |
| Vert sur vert 10 % | Pastilles « Active », « done » | 3,96 | 4,02 | 3,35 | 3,67 | 5,47 |
| Texte atténué sur fond | Métadonnées, dates | 5,45 | 5,55 | 4,43 | 5,40 | 4,46 |
| Texte atténué sur surface | Même texte dans une carte | 5,78 | 5,88 | 4,55 | 6,22 | 3,60 |
| Texte d'accent sur teinte | Entrée de navigation active, pastilles | 4,84 | 5,13 | 4,44 | 4,47 | 4,61 |
| Texte du bouton principal | « Mark paid », « Approve », « Once » | 5,04 | 4,97 | 8,31 | 3,50 | 6,24 |
| Rouge sur surface | Erreurs, critère contredit | 5,14 | 5,25 | 4,05 | 5,63 | 2,46 |
| Anneau de focus sur fond | `:focus-visible` (accent) | 3,14 | 3,22 | 1,85 | 3,50 | 6,24 |

- **Sur les huit thèmes** : les lignes à `opacity-60` (mémoire remplacée ou supposée) tombent entre 2,2 et 3,0:1, et la bordure vaut 1,2 à 1,45:1 contre le fond. Une case à cocher, un champ ou un interrupteur éteint ne se distingue que par cette bordure ; la case de grant est dans ce cas.
- **Conséquence produit** : l'état « Couldn't check », que la spec veut impossible à confondre avec « nothing new », est le texte le moins lisible de Today sur le thème par défaut de l'assistant.

### Clavier et focus

| Constat | Mesure ou source | Correction |
| --- | --- | --- |
| Le focus retombe sur `body` après « Mark paid » et après « Reject » | Mesuré : `document.activeElement` vaut `BODY` | Garder la carte montée et déplacer le focus sur la ligne d'accusé ou sur Undo |
| Panneaux latéraux de WithNav sur téléphone faits main | Ni `role="dialog"`, ni `aria-modal` ; le focus reste sur le déclencheur ; Échap ne ferme pas ; Tab atteint la page derrière | Utiliser `drawer.tsx` ou `sheet.tsx`, déjà dans `components/ui/`. Le README affirme que `seg.tsx` est le seul composant local |
| Settings › Layers : les lignes d'agents sont des `<tr onClick>` | Ni `tabindex`, ni bouton dans la ligne | Un bouton par ligne, ou un groupe radio |
| Preuve d'un critère de Goal, « why picked » d'une mémoire | Infobulles sur des `<span>` sans `tabindex` : survol seulement, donc rien au clavier ni au doigt | Un bouton, ou le texte visible sous la ligne |
| Nom complet d'un fichier tronqué | Attribut `title` seul ; la spec demandait Badge et Tooltip | Idem |
| Navigation de l'assistant sous 900 px | Cinq boutons sans nom accessible : le libellé passe en `display: none`, l'icône est `aria-hidden` | `sr-only` au lieu de `hidden`, plus une infobulle |
| Message de rejet | Le champ vient après les boutons ; Entrée ne fait rien | Champ avant les boutons, Entrée = Reject |

### Lecteurs d'écran

- Le transcript entier est `role="log" aria-live="polite"` et contient des cartes qui portent elles-mêmes `role="status"`. Chaque jeton diffusé et chaque changement d'état serait annoncé, parfois deux fois. Réserver la région vivante à une ligne d'état (« Nav is waiting for you: … »).
- Les puces de preuve disent « NAS reachable » et « container exited (1) » de la même voix : réussite et échec ne passent que par une icône `aria-hidden` et par la couleur.
- 36 écarts entre nom visible et nom accessible (WCAG 2.5.3) : « Search or run » s'appelle « Command palette » ; les modèles s'appellent « Use omniroute/… ».
- `aria-label` sur des `<span>` sans rôle (seuils du pipeline), deux `main` dans Pipeline, Work detail passe de h1 à h3, Session et Subagent n'ont pas de h1.

### Cibles tactiles et taille du texte

`ASSISTANT.md` demande des boutons de 44 px sur téléphone. Dans le cadre 390 px :

| Écran | Contrôles | Sous 44 px | Sous 24 px (WCAG 2.5.8) | Exemples |
| --- | --- | --- | --- | --- |
| Assistant, Today | 24 | 17 | 4 | « Mark paid », « Approve », « Not now » : 32 px ; interrupteur 32 × 18 |
| WithNav, Session | 29 | 25 | 9 | « Once », « Reject » : 28 px ; « accept », « undo », « open » : 16 px |
| WithNav, Memory | 44 | 33 | 4 | « Accept », « Reject » : 28 px |

Le texte de base est à 13 px. La part des caractères à 12 px ou moins est de 38 % sur Today, 54 % sur Session et 49 % sur Memory (dont 29 % à 11 px). Pour un outil lu sur téléphone entre deux tâches, viser 15 à 16 px de base sur écran tactile.

### Ce qui passe

Mouvement réduit respecté (pression, disclosures, liste Needs you), survol réservé aux souris, champs à 16 px sur écran tactile, pas de défilement horizontal du contenu à 320 px, dialogue de confirmation avec le focus sur Deny.

## Ergonomie de l'assistant personnel

Today se lit en deux secondes et dit la bonne chose en premier (« 2 things need you. »). Les faiblesses sont dans ce qui suit une réponse : l'accusé, l'annulation, et ce que l'interface promet qu'il s'est passé.

| Constat | Gravité | Recommandation |
| --- | --- | --- |
| **L'accusé perd son objet.** Après une réponse, la carte devient « Marked paid · Budget cancelled the reminder… » sans le nom de la facture. Deux paiements donnent deux lignes identiques | Critique | Garder l'en-tête de la carte et replier seulement les options, comme le fait `DecisionCard` dans `crates/assistant/web` |
| **Undo promet plus que le serveur.** v2 garde Undo tant qu'on reste sur Today. `API.md` : jeton à usage unique, valable dix secondes, refusé si l'état a changé. `ASSISTANT.md` : la carte se replie après 5 s | Critique | Une seule règle. Soit l'annulation est liée à l'état (« Undo paid » tant qu'aucun reçu n'est arrivé, ce que le détail propose déjà), soit le bouton montre son délai et disparaît |
| **Le texte annonce des effets que le moteur n'exécute pas.** Après Approve : « Ops removed the lock and restarted photo-sync. The first sync passed. » `API.md` : répondre enregistre la réponse, rien n'est exécuté ; aucune persona n'a d'outil qui agit | Critique | Quatre issues distinctes sur la carte : enregistré, à vous de faire ; en cours ; exécuté et vérifié ; issue inconnue (spec moteur §6.5) |
| **Aucune course ni panne n'est dessinée.** `409 stale` quand Telegram a répondu une seconde avant, réponse non envoyée, session expirée, serveur hors ligne | Critique | Reprendre les états de la carte existante et de `SessionGate` ; ajouter « Answered in Telegram just before you » |
| **« Pay … » n'aide pas à payer.** Le seul bouton est « Mark paid » ; bénéficiaire, montant et référence sont plus bas, dans le détail | Modéré | Bénéficiaire et référence sur la carte, avec copie en un geste |
| **Les preuves ne s'ouvrent pas.** Puces et liste Evidence sont statiques ; seul « Open the run » agit | Modéré | Ouvrir le PDF ou le mail ; dire quand la référence ne résout plus (la spec moteur prévoit que les mails sont supprimés) |
| **Téléphone.** Cinq onglets au lieu des quatre prévus avec Ask dans l'en-tête ; boutons de réponse à 32 px à côté d'options à 52 px | Modéré | Trancher l'écart avec la spec ; une seule hauteur de 44 px pour toute réponse |
| **Studio : l'activation n'est pas une carte.** Bouton Activate dans un panneau, cas de test toujours « 4 of 4 pass », diff en pseudo-texte. Spec moteur §6.3 et zoom 3 : carte liée au changement exact, miroir Telegram, expiration à 1 h, simulation sur N événements réels avec coût estimé puis réel | Modéré | Dessiner l'échec d'un test, le coût, la carte retirée puis renvoyée quand le brouillon change |
| **Studio contredit le serveur.** « Budget moved the open November reminder to Sun 6 Dec. » Le README du crate : les factures et rappels existants ne sont pas replanifiés ; Revert n'annule aucun effet | Modéré | Aligner le texte, ou décider que le comportement change et l'écrire dans la spec |
| **Suppression définitive.** Une ligne d'avertissement orange ; `ASSISTANT.md` demandait un `AlertDialog` avec le focus sur Cancel | Modéré | Appliquer la règle écrite |
| **Seule la santé des sources est montrée.** Rien pour le canal sortant : `failed_deliveries`, `ambiguous_sends`, `repair_needed`, `gap_at` | Modéré | « Couldn't deliver » sur Today, au même rang que « Couldn't check » : un rappel non livré est aussi invisible qu'une source muette |
| **Reconnect ne mène nulle part.** C'est une saisie de secret ; la spec moteur §7.5 impose une page à usage unique, jamais une valeur dans un chat | Mineur | Dessiner cette page |
| **Ask répond instantanément.** L'API met le message en file (`202`, `awaiting`), peut renvoyer un avis `failed: true` ou un message portant une décision | Mineur | États en attente, échec, et carte de décision dans le fil |
| `midTrunc` coupe aussi des citations (« “Règlement…le 01/12/2026” ») | Mineur | Le réserver aux noms de fichiers |

## Ergonomie de WithNav

La carte de permission est la meilleure pièce de v2. Ce qui l'entoure casse à des largeurs ordinaires, et une session en attente ne vous amène pas à ce qui attend.

| Constat | Gravité | Recommandation |
| --- | --- | --- |
| **Memory se superpose à lui-même sous environ 1 140 px.** À 1 100 px de large, la liste déborde de 975 px sur le détail ; sur téléphone, de 1 427 px. Les filtres Kind sont coupés à 390 px (« environment » tronqué, « pitfall » hors cadre) | Critique | Une seule colonne qui défile quand le détail passe dessous ; détail en écran poussé sur téléphone ; filtres qui passent à la ligne |
| **La navigation disparaît.** Sous 900 px la barre latérale est masquée et le bouton pour l'ouvrir n'existe qu'en mode « Phone » du prototype. Sous 1 180 px le panneau droit (Goal, Ledger, Memory) disparaît sans bouton. `MEMORY.md` demande un panneau qui se replie à partir de 900 px, donc qui reste atteignable | Critique | Des seuils pilotés par la largeur réelle, pas par le sélecteur du prototype |
| **Une session en attente s'ouvre en haut.** Le transcript démarre à `scrollTop` 0 ; la carte en attente est 1 000 px sous la ligne de flottaison | Critique | Ouvrir sur la carte en attente ; pastille fixe « 1 waiting ↓ » ; le clic depuis « Waiting for you » atterrit sur la carte |
| **« Once » reste le bouton plein quand Metacognition dit d'attendre** (« Deletes files in another tool's cache directory… ») | Modéré | Aucun bouton principal quand la revue dit wait ; libellé « Allow once » |
| **États de carte manquants.** `MEMORY.md` §5 : « already started » après Hold. Carte protégée en attente. Et les quatre états que `webui/` gère déjà | Modéré | Les ajouter avant de déclarer la carte de référence |
| **InstinctFlow est une visionneuse.** La liste des flows n'apparaît qu'au-delà d'environ 1 700 px (masquée à 1 280 et à 1 440) : c'est le seul moyen de changer de flow. Pas de barre d'ajout de nœuds, pas de curseur de seuil, pas d'inspecteur de trigger, budget et timeout non éditables. Sur téléphone, des nœuds d'environ 70 px | Modéré | `INSTINCTFLOW.md` décrit un éditeur : soit le dessiner, soit dire que v2 ne couvre que la lecture. Sur téléphone, le chemin pris en texte suffit |
| **Memory : les trois gestes difficiles sont des coquilles.** Edit ouvre un dialogue qui ne demande qu'une raison, sans champ à modifier. « Edit then accept » et « Change scope » ne font rien, alors que `webui/` a un `WideningDialog`. Le filtre Authority manque ; « seen in N sessions » est un nombre nu | Modéré | Ce sont précisément les gestes où `MEMORY.md` place la confiance (formulation exacte, portée) |
| **Settings s'écarte de `SETTINGS.md`.** Curseur 1–64 au lieu d'un stepper, alors que Settings écrit aussitôt `config.json` à chaque cran. Cartes Appearance inertes : aucun moyen de changer de thème dans le produit. Catalogue à plat et inerte. Aucun changement de modèle pour Reflex, Instinct, Metacognition. Pas de table d'en-têtes ni de « Used by » dans Gateways. Recherche inerte | Modéré | Stepper ; sélecteur de famille et clair/sombre dans le produit ; `SETTINGS.md` ne connaît que 4 identifiants de thème, v2 en montre 8 |
| **Pipeline est en lecture seule.** Cases sans gestionnaire, seuils fixes, Save et Revert inertes | Modéré | Même choix que pour InstinctFlow |
| **La palette affiche des raccourcis du TUI que le navigateur réserve** (ctrl+t, ctrl+l) ou qui n'existent pas sur le web (tab, g w) | Mineur | N'afficher que ce qui fonctionne ici |
| **Composer.** Entrée n'envoie pas (elle envoie dans Ask) ; les actions du transcript (« accept · review · undo ») sont des liens de 16 px aux noms non uniques | Mineur | Même règle d'envoi partout ; nommer chaque action avec son objet |
| **États vides et de chargement.** Pipeline, InstinctFlow et Subagent n'ont pas d'état vide, alors que le README en promet un par écran. `MEMORY.md` demande aussi chargement et serveur injoignable | Mineur | Ajouter Loading et Error au sélecteur Data |
| **Question de Nav.** Une fois répondue, les autres options sont désactivées, sans retour possible, alors qu'un verdict de remarque s'annule | Mineur | Dire si la réponse est définitive, sinon offrir de la changer |

## Respect des features attendues

v2 respecte bien `ASSISTANT.md` et les specs `docs/design/` de WithNav pour le chemin de lecture. Il ne couvre pas la spec moteur de l'assistant, ni les chemins d'édition de WithNav.

### Assistant : les huit surfaces web de la spec moteur (§10.2)

| Surface attendue | Dans v2 | Écart |
| --- | --- | --- |
| 1. Conversation avec le coordinator | Ask | Ni attente ni échec ; pas de saisie de secret dans la conversation |
| 2. Kanban | Work, une liste groupée par prochain acteur | Pas d'ajout de tâche pour une persona (user story 9). Les états blocked avec sa raison, failure et cancelled n'existent pas ; ni relance, ni annulation. `ASSISTANT.md` disait « a list, not a board » : la contradiction est à trancher |
| 3. Workflows : graphe, droits, simulations, historique des runs | Studio : étapes, decision flow, runs, May et Never | Un run est une ligne de chemin, sans détail (décisions, sorties, effets). Pas d'état « invalid » après trois échecs (§6.4) |
| 4. Personas : outils, droits, mémoire, budget | Team : May, Never, Owns | Ni outils, ni mémoire, ni budget, ni pause et reprise (zoom 4 §5), ni création d'une persona (story 4) |
| 5. Entrées et leur santé | Sources sur Today et Team | Pas de parcours « connecter une entrée » (story 1) |
| 6. Pages de saisie de secret, création d'extension N2 | Aucun écran | Stories 7 et 13 |
| 7. Mails rejetés par le filtre d'injection | Aucun écran | Story 8 |
| 8. Réglages du déployeur | Un interrupteur Quiet hours | Modèles, clés, budgets, fuseau, apparence, bot et topics Telegram, rétention (story 15) |

Manquent aussi, hors de cette liste : l'expiration d'une carte après une heure (§6.3), l'issue inconnue annoncée une fois (story 11), la carte de permission d'outil d'une persona (« Allow once », « Deny », dans `API.md`), l'appairage du navigateur et l'approbation initiale du workflow facture, pour laquelle le README du crate note « There is no setup screen yet ».

### Assistant : ce que `ASSISTANT.md` demandait

| Attendu | État |
| --- | --- |
| Les quatre parcours (facture, reçu ambigu, veille de prix, incident délégué) | Tenus, sur le bureau et à 390 px, avec six tests de règles |
| Une réponse ferme la question sur les deux surfaces ; retrait quand la question devient sans objet | Tenu |
| Ligne discrète « 1 suggestion expired … without asking you » | Absente : après « Jump to Friday » la section disparaît sans trace. L'application existante l'affiche |
| Boutons de 44 px sur téléphone ; barre de 4 onglets, Ask dans l'en-tête | Non tenu : 32 px, 5 onglets |
| Work en tableau Item · Next move · Waiting for · When | Remplacé par des groupes ; « Waiting for » n'est plus sur la ligne |
| Puce de preuve : Badge et Tooltip | `title` natif |
| `AlertDialog` pour une suppression définitive | Absent |
| Notification navigateur, une par question, fermée partout à la réponse | Non montrée pour l'assistant |

### WithNav : par spec

| Spec | Tenu | Écart |
| --- | --- | --- |
| `README.md` (session, sélecteur de modèle, palette, subagent, pipeline) | Transcript, remarque et verdicts, wake, surcharge de session avec « Back to config », groupes repliables, fil d'Ariane du subagent, Replay | Pipeline non éditable ; Steer, Stop et Delegate inertes |
| `MEMORY.md` §1 à §3 | Filtres portée, type, statut, épinglé ; liste ; détail avec citation, versions et diff, relations, « seen by » ; question du nouveau projet | Filtre Authority ; Edit, Change scope, « Edit then accept », Attach, Rename, Create group inertes |
| `MEMORY.md` §4 | Goal, Ledger, Memory dans le panneau ; lignes Remembered et Proposed ; goal note ; entrées de palette | Preuve d'un critère au survol seulement |
| `MEMORY.md` §5 | Les cinq états de revue, plus Held ; découpage d'une commande composée ; conséquence en une ligne ; mention Protected | « already started » ; aucun état d'envoi |
| `MEMORY.md` §6 et États | Notification, pastille par session, pastille globale, sourdine par session | Chargement, erreur serveur, mise en page ≥ 900 px avec panneau replié |
| `SETTINGS.md` | Permissions en trois étapes, scratch dirs, préréglages du watchdog, quatre couches | Voir la ligne Settings de la section précédente |
| `INSTINCTFLOW.md` | Anatomie des nœuds (30, 60, 24, 22 px), mode run, barre de run, vue TOML | Barre d'outils, inspecteurs par type de nœud, catalogue d'entrées, liste des flows sous 1 700 px |

## Cohérence des documents et du système de design

Le README de v2 affirme cinq choses que le code ne tient pas, et trois documents donnent trois durées pour le même geste.

| Affirmation du README v2 | Ce que montre le code |
| --- | --- |
| « Every interactive part is a component from `src/components/ui/` » | 43 sites de `<button>` natif sur 105 |
| « The only local component is `src/components/seg.tsx` » | `Overlay` dans `withnav/app.tsx` est un panneau modal fait main ; les cases de comparaison de versions sont des `<input type="checkbox">` |
| « Empty: every screen has a calm empty state » | Pipeline, InstinctFlow et Subagent affichent les mêmes données en Empty |
| « Nothing is clipped » | Filtres de Memory et onglets de Settings coupés à 390 px ; colonne Variant hors cadre |
| Les contrôles du prototype sont `data-agent-hidden` | « Hide Telegram » est visible du pont |

- **Trois durées pour l'accusé.** 5 secondes puis repli (`ASSISTANT.md`), jeton d'annulation de 10 secondes (`API.md`), jusqu'à ce qu'on quitte Today (v2).
- **Couleurs d'état.** `ASSISTANT.md` réserve le rouge au workflow en échec. v2 rend « Failing » et un run « failed » avec la teinte d'accent, donc en vert sur Moss, comme « Your move ». L'orange porte trois sens : source non vérifiée, nouvelle permission, workflow en échec.
- **Échelle typographique.** Huit tailles entre 10 et 15 px, écrites en valeurs arbitraires (`text-[11px]`, `text-[11.5px]`, `text-[13px]`, `text-[15px]`). Quatre crans nommés suffiraient et rendraient le passage à 15–16 px sur téléphone possible en un endroit.
- **Thèmes.** `SETTINGS.md` et `MEMORY.md` ne connaissent qu'Ayu et Nord ; v2 prend Moss et Tide par défaut. Ayu Light et Nord Dark sont les deux thèmes qui échouent le plus aux contrastes.
- **Dépendance.** `@ui-sdk/react` est en `0.1.0-beta.24`, sa version la plus récente, encore en bêta. Toute la couche de contrôles des deux produits et le pont en dépendent, et le pont suppose WebMCP. L'application existante est sur Base UI 1.9. Épingler la version exacte et garder le pont optionnel.
- **Dépôt.** `docs/design/v2/` n'est pas suivi par git. `ASSISTANT.md` et le brief existent en deux exemplaires (projet claude.ai et worktree, ce dernier modifié sans commit).

## Ce qui fonctionne et qu'il faut garder

- **L'ordre de Today.** Un titre qui compte ce qui vous attend, puis Needs you, Couldn't check, The team is handling, Worth a look. Aucun domaine n'apparaît dans la structure.
- **L'anatomie de la carte de décision.** Type, persona qui demande, contexte en un paragraphe, preuves, options, et la ligne « Also asked in Telegram › Budget. One answer closes both. » Le retrait avec sa raison (« Withdrawn — recovered without intervention ») évite le bouton mort.
- **« Couldn't check » n'est pas « nothing new ».** Section à part, dernière vérification réussie, phrase explicite. Il reste à la rendre lisible.
- **La carte de permission WithNav.** Ligne complète conservée, découpage présenté comme une explication, partie en cause surlignée, conséquence en une ligne, raisonnement de la revue au-dessus des boutons, et « Relied on » qui cite la demande du Captain avec son âge (« 31 turns ago »).
- **La mémoire.** Étiquette d'autorité, citation exacte avec sa session, versions avec diff, « now » et « proposed » côte à côte, et la phrase « Memory informs Nav. It never authorizes a call. »
- **La surcharge de modèle.** « Session override · config.json unchanged · Back to config » dit exactement ce qui est écrit et ce qui ne l'est pas.
- **Les règles en code testé.** `model.ts` est un réducteur pur avec six tests qui portent les règles du produit ; le panneau Telegram simulé et Simulate rendent les règles entre surfaces vérifiables à la main.
- **Worst case.** `makeWorst` remplace les valeurs à la frontière des données ; `midTrunc` garde l'extension des fichiers.
- **La retenue du mouvement.** Rien ne s'anime sur ce qui sert vingt fois par jour ; `popLayout` pour la liste Needs you ; mouvement réduit respecté.
- **Le dialogue de confirmation.** Focus sur Deny, phrase construite depuis les données pour la permission et la mémoire, jamais de « toujours autoriser ».

## Priorités recommandées

La première est une décision et un document, pas du code : elle conditionne tout ce qui suit.

1. **Dire ce qu'est v2.** Réécrire le brief sur l'existant (`crates/assistant/web`, `API.md`, spec moteur). Choisir entre « cible visuelle pour migrer l'application » et « remplacement ». Trancher le vocabulaire affiché (Work item ou kanban task, Decision ou card) et la question liste ou kanban. Ajouter au README de v2 une section « non couvert ».
2. **Refaire la règle owner-only.** Confirmation par défaut pour tout ce qui parle ou décide pour le propriétaire, refus compris. Acteur enregistré côté serveur sur chaque réponse. Grant lié au delta exact. File d'attente dans `bridge.ts`. Références stables au lieu des libellés. Navigation, listes et contenu visibles du pont.
3. **Lever les blocages d'accessibilité.** Focus conservé après une réponse. 44 px pour toute réponse sur écran tactile. Orange et vert des thèmes clairs assombris jusqu'à 4,5:1, pastilles comprises. Noms accessibles de la navigation repliée. `Overlay` remplacé par Drawer. Preuves et « why picked » atteignables sans survol.
4. **Dessiner les états qui manquent.** Envoi, échec, réponse arrivée trop tard, carte expirée, issue inconnue, « enregistré, à vous de faire », chargement, serveur hors ligne, appairage. Ajouter Loading et Error au sélecteur Data pour qu'ils restent visibles.
5. **Réparer la mise en page de WithNav.** Memory sous 1 140 px. Barre latérale et panneau droit atteignables à toute largeur. Ouverture d'une session sur la carte en attente.
6. **Couvrir la spec moteur de l'assistant**, dans cet ordre : page de saisie de secret (elle débloque Reconnect), santé du canal sortant sur Today, budget et pause d'une persona, mails rejetés, réglages du déployeur, détail d'un run.
7. **Décider du périmètre d'édition de WithNav.** Soit dessiner l'édition de Memory (formulation, portée), d'InstinctFlow et du pipeline, soit écrire que v2 n'en couvre que la lecture et que `webui/` reste la référence pour le reste.
8. **Ajouter des tests là où la confiance repose.** Le pont (une action marquée ne passe jamais sans oui), le focus après réponse, un passage axe-core par écran et par thème, un rendu Worst case à 390 px et à 1 100 px.
