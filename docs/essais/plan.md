# Plan d'essai : le panneau VS Code de WithNav prend l'écran de conversation de nav web

Écrit depuis la spec « le panneau VS Code prend l'écran de nav web », révision 5 du 31/12/2026 (les six
questions ont leur réponse).

## Environnements

Tout se joue dans une VM d'essai (`./run.sh` dans tmux, VNC 5961),
jamais sur le poste du propriétaire, même sur écran virtuel. Elle est éteinte après l'essai. Modèle
factice, aucune vraie clé, aucun appel payant. nav web s'y ouvre dans Chromium (`nav web --no-open`).

- **Ancien** : instantané `ancien-0.16.1` (extension 0.16.1 publiée). Trois onglets, le deuxième actif :
  réponse longue avec sélection, raisonnement avec sélection `src/a.py:9-14`, quatre autorisations
  accordées. Une étoile sur le modèle `autre/petit`, une sur l'agent `relecteur`. C'est la version de
  comparaison : un écart de comportement s'y rejoue d'abord.
- **Bosco** : une instance jetable sur le même faux modèle, dossier neuf, ouverte dans Chromium ; aucune
  donnée réelle, ni Telegram ni serveur extérieur. Fichiers d'essai : une image, un CSV, un fichier vide, un
  fichier de 21 Mo. `#dehors` fait écrire hors du dossier de la persona, ce qui demande un accord.
  Comparaison : Bosco construit au commit de départ de la branche (`b745928d2`), avec son propre dossier neuf.
- **Neuf** : le même projet, la version essayée, conversations vides.
- **Scénarios** : *Neuf*, chaque comportement du modèle factice appelé par un mot-clé dans le message :
  `#lire`, `#autorise`, `#tard` (autorisation après 8 s), `#quatre`, `#auto` (Nav accorde seul), `#ouvre`,
  `#cinq` (cinq actions, un échec), `#question`, `#libre`, `#secret`, `#pas` (plus de pas, plafond à 8),
  `#garde` (pause de la garde), `#long`, `#lent` (une minute), `#sous-agent`, `#sous-lent`, `#sous-pas`,
  `#mcp`, `#photo`, `#pense`, `#erreur`. `/compact` dure 20 s (réglable, ou en erreur). Projet : `src/a.py`,
  `src/main.py`, images, PDF, image trop lourde. Modèles de deux fournisseurs avec variantes, agent
  `relecteur`, skill `essai`, serveur MCP `essai` (application, image, invite). Flow `essai-reveil` :
  enregistrer un fichier avec 3 lignes changées réveille Nav ; `REMARQUE` dans le fichier demande une
  remarque.

Le panneau blanc au tout premier lancement d'un profil vide existe déjà en 0.16.1 : pas un défaut.

---

# Ordre de passage

Si le temps manque, les passes non jouées sont notées « non joué » dans le suivi.

1. **Passe 1, ce que le propriétaire fait ce matin (le premier cas enchaîne tout ; les suivants détaillent)** : `parcours-de-bout-en-bout`, `mise-a-jour-reprend-les-onglets`, `deux-conversations-en-parallele`, `ouvrir-et-fermer-des-onglets`, `pastille-des-onglets`, `selection-jointe-au-message`, `message-autorisation-reponse`, `autorisation-ne-vole-pas-le-clavier`, `reponses-aux-autorisations`, `envoi-pendant-une-autorisation`, `redemarrage-du-serveur-nav`, `rechargement-de-la-fenetre`, `envoi-ne-retire-que-ce-qui-est-parti`, `commandes-habituelles`, `images-jointes`.
2. **Passe 2, Bosco, qui partage la saisie et la carte d'autorisation** : `bosco-message-et-texte-ecrit-pendant-l-envoi`, `bosco-autorisation`, `bosco-pieces-jointes-et-fichier-refuse`, `bosco-commande-barre-oblique`, `bosco-rechargement-de-la-page`, `bosco-rien-de-nouveau-a-l-ecran`.
3. **Passe 3, l'éditeur, la liste et les cartes** : `chemin-cite-ouvre-le-fichier`, `nav-ouvre-un-fichier-lui-meme`, `contexte-decochable`, `commandes-de-la-palette-panneau-ferme`, `onglet-cache-garde-le-defilement`, `bypass-premiere-activation-confirmee`, `liste-recherche-filtres-clavier`, `suppression-toujours-confirmee`, `question-a-choix`, `secret-donne-puis-revoque`, `pause-et-reprise`, `sous-agents`, `palette-complete-sans-lancer`, `commande-refusee-garde-le-texte`, `compaction-sans-bloquer`, `choix-du-modele`, `choix-de-l-agent`, `page-de-reglages`, `application-mcp-reste-liee`, `remarques-et-suggestions-restent`, `panneau-etroit`.
4. **Passe 4, les ajouts partagés, l'allure et les cas rares** : `nav-web-reste-correct`, `liste-agent-modele-et-nombre-de-messages`, `couleurs-diff-et-etiquette-mermaid`, `duree-du-tour`, `copier-un-bloc-de-code`, `etoiles-de-modeles`, `une-ligne-par-action`, `une-seule-bande`, `themes-clair-sombre-contraste`, `taille-du-texte`, `liste-en-colonne-quand-large`, `page-de-reglages-sans-nav`, `jauge-de-contexte`, `jauge-apres-reconnexion`, `commandes-avant-le-premier-message`, `variantes-proposees-par-variant`, `onglet-ferme-pendant-le-premier-envoi`, `autorisation-reglee-ailleurs`.

---

# 1. Parcours nominal

## mise-a-jour-reprend-les-onglets
- Critère : « Mise à jour depuis la 0.16.1 avec trois onglets ouverts : les trois sont là, le même est actif. »
- Environnement : Ancien, trois conversations ouvertes en onglets (dont une avec sélection jointe), le deuxième actif.
- Étapes : installer la nouvelle extension ; « Reload Window » ; ouvrir le panneau ; parcourir les onglets ; écrire dans l'un.
- Attendu : mêmes trois onglets, même ordre, même actif ; les anciens messages se relisent, sans bloc `<editor-context>` brut ; la réponse arrive.

## selection-jointe-au-message
- Critère : « Il sélectionne du code et écrit. La puce au-dessus de la saisie dit ce qui part (`src/a.py:9-14 selected`). » « Le message envoyé montre le texte et une puce courte ; le bloc brut n'apparaît ni dans la conversation, ni dans un titre. »
- Environnement : Neuf.
- Étapes : ouvrir `src/a.py`, sélectionner les lignes 9 à 14, écrire un message, l'envoyer ; regarder la puce avant et après, le titre de l'onglet et la liste.
- Attendu : puce en direct avec le bon fichier et les bonnes lignes, qui suit la sélection ; message envoyé avec une puce courte ; aucun bloc brut. La demande reçue par le modèle factice contient fichier, ligne et sélection.

## message-autorisation-reponse
- Critère : « Message, outil, autorisation, réponse en Markdown. »
- Environnement : Scénarios.
- Étapes : Maj+Entrée pour écrire deux lignes, Entrée ; accorder « Once » ; lire la réponse ; déplier le raisonnement.
- Attendu : lecture puis demande d'autorisation puis réponse en direct, le bas est suivi ; titres, listes, tableau et code mis en forme ; la saisie grandit avec le texte.

## chemin-cite-ouvre-le-fichier
- Critère : « `src/a.py:6` ouvre le fichier ligne 6 depuis le texte, le code, un lien, une ligne d'outil et un réveil. Hors du dossier : un message le dit. »
- Environnement : Scénarios ; réponse qui cite ces formes et un chemin hors du projet ; un réveil de Nav provoqué par une modification de fichier.
- Étapes : cliquer chaque forme, puis le chemin hors du projet.
- Attendu : chaque clic ouvre `src/a.py`, curseur ligne 6 ; hors du dossier, un message le dit et rien ne s'ouvre.

## nav-ouvre-un-fichier-lui-meme
- Critère : « Dans une conversation neuve, demander « ouvre src/main.py ligne 6 » : Nav l'ouvre lui-même, sans clic. » « Sur un onglet neuf, puis après être passé par un autre onglet : Nav ouvre un fichier à la demande. »
- Environnement : Scénarios, `src/main.py` fermé.
- Étapes : demander l'ouverture dans un onglet neuf ; fermer le fichier ; passer sur un autre onglet, revenir, redemander.
- Attendu : le fichier s'ouvre à la ligne 6 les deux fois, sans clic.

## deux-conversations-en-parallele
- Critère : « Deux conversations travaillent en même temps. Changer d'onglet garde texte, image jointe, place dans la conversation et modèle choisi, et met le curseur dans la saisie. »
- Environnement : Scénarios (réponses lentes).
- Étapes : dans l'onglet 1, lancer une réponse lente, taper un brouillon, joindre une image, choisir un modèle, remonter dans le texte ; **+** ; lancer l'onglet 2 ; revenir à l'onglet 1.
- Attendu : les deux avancent ; brouillon, image, place et modèle inchangés ; curseur dans la saisie ; le titre de la conversation est celui de l'onglet, sans en-tête en plus.

## onglet-cache-garde-le-defilement
- Critère : « Un onglet caché qui suivait le bas le suit encore au retour ; un onglet où Pixma lisait plus haut n'a pas bougé. »
- Environnement : Scénarios, réponse longue et lente.
- Étapes : lancer la réponse dans l'onglet 1 en restant en bas, passer à l'onglet 2, revenir ; recommencer après être remonté.
- Attendu : premier essai, on voit la fin ; second, on est à la même ligne.

## rechargement-de-la-fenetre
- Critère : « Après « Reload Window » : mêmes onglets, même onglet actif, et un nouveau message reçoit sa réponse dans deux d'entre eux. »
- Environnement : Neuf, trois onglets avec chacun un échange, le deuxième actif.
- Étapes : « Developer: Reload Window » ; écrire dans deux onglets.
- Attendu : mêmes onglets, même actif, deux réponses.

## redemarrage-du-serveur-nav
- Critère : « Serveur nav tué puis relancé, avec une autre adresse et un autre jeton : la conversation est reprise sans geste ni rechargement. Un nouveau message y reçoit sa réponse ; aucun ancien message n'est en double. » « Redémarrage du serveur avec plusieurs onglets : chacun est repris une fois, aucun n'est perdu. »
- Environnement : Scénarios, trois onglets avec un échange chacun.
- Étapes : tuer le processus `nav serve` dans la VM ; regarder le panneau ; attendre la relance (ou relancer) ; vérifier que l'adresse a changé ; écrire dans chaque onglet ; demander à Nav d'ouvrir un fichier.
- Attendu : une ligne dit que la connexion est coupée ; reprise sans geste ; aucun onglet perdu, aucun message en double, chaque onglet répond ; le fichier s'ouvre.

---

# 2. Onglets et liste

## pastille-des-onglets
- Critère : « Pastille de l'onglet, la première qui s'applique : t'attend (autorisation, question, secret ou pause sans réponse), erreur, en cours, fini. »
- Environnement : Scénarios, plusieurs onglets.
- Étapes : provoquer dans un onglet, puis le quitter : autorisation, question, secret, pause, erreur, réponse lente, réponse finie.
- Attendu : « t'attend » pour les quatre premiers (jamais « en cours » pour une autorisation), puis « erreur », « en cours », « fini » ; la liste montre la même pastille.

## ouvrir-et-fermer-des-onglets
- Critère : « Rouvrir une conversation ouverte montre son onglet ; croix, clic du milieu et Suppr ferment ; fermer le dernier laisse un onglet vide ; `/new` garde l'onglet, + en ajoute un. » Bande « sur une seule ligne, qui défile quand il y en a trop ».
- Environnement : Neuf.
- Étapes : ouvrir 13 onglets ; faire défiler la bande ; passer d'un onglet à l'autre avec Tab ; rouvrir depuis la liste une conversation déjà ouverte ; fermer de chacune des trois façons ; `/new` ; fermer tout.
- Attendu : une seule ligne qui défile ; pas d'onglet en double ; chaque façon ferme ; `/new` vide l'onglet courant ; reste un onglet vide.
- Retrait accepté : limite de 12 onglets, menu « » N », flèches entre onglets.

## liste-recherche-filtres-clavier
- Critère : « La liste se cherche par titre ou identifiant, se parcourt aux flèches, s'ouvre par Entrée ; ses quatre filtres marchent ; celles qui attendent sont en tête. » « Titre, date, nombre de messages, sous-agents. »
- Environnement : Scénarios ; une conversation qui attend, une active, une en erreur, plusieurs finies.
- Étapes : ☰ ; chercher un titre puis un identifiant ; flèches puis Entrée ; essayer All, Active, Waiting for you, Errors.
- Attendu : chaque recherche et filtre montre les bonnes lignes, avec titre, date, nombre de messages et sous-agents ; celle qui attend est en tête ; Entrée ouvre la bonne.

## liste-en-colonne-quand-large
- Critère : « À 900 px et plus, elle est une colonne que ☰ cache, et ce choix est retenu. »
- Environnement : Neuf.
- Étapes : élargir le panneau à 900 px ; cacher avec ☰ ; recharger ; réafficher ; rétrécir.
- Attendu : colonne à côté de la conversation ; le choix survit au rechargement ; en étroit, la liste redevient un écran.

## liste-agent-modele-et-nombre-de-messages
- Critère : « Chaque ligne de la liste montre agent et modèle (nom court), dans VS Code et dans nav web, conversation ouverte ou non. Le nombre de messages de la conversation affichée est visible dans les deux. »
- Environnement : Scénarios, conversations avec des agents et des modèles différents, dont une fermée.
- Étapes : ouvrir la liste dans VS Code puis dans nav web ; envoyer un message et relire le nombre.
- Attendu : agent et nom court sur chaque ligne ; « N msgs » à droite de la bande (VS Code), à côté du titre (nav web), égal à celui de la liste.

## suppression-toujours-confirmee
- Critère : « Supprimer demande confirmation et dit combien de sous-agents partent. Accepté : ses onglets se ferment. » « « Delete Conversation… » de la palette fait choisir la conversation. »
- Environnement : Scénarios, une conversation ouverte avec un sous-agent, et d'autres.
- Étapes : corbeille de la liste, annuler puis accepter ; touche Suppr sur une autre ; « Delete Conversation… » de la palette, choisir, confirmer.
- Attendu : toujours une confirmation, avec le nombre de sous-agents ; annuler ne change rien ; accepter retire la ligne et ferme son onglet.
- Retrait accepté : clic droit « Delete » dans la liste.

## bypass-premiere-activation-confirmee
- Critère : « Bouclier, palette et `/bypass on` : la première activation demande confirmation. Annuler ne change rien ; confirmer ne change que l'onglet visé. » « Désactiver ne demande rien. » « YOLO […] s'affiche. »
- Environnement : Scénarios, deux onglets ; une conversation neuve pour chaque façon d'activer ; un lancement de Nav en YOLO.
- Étapes : activer par chaque façon, annuler puis confirmer ; regarder l'autre onglet ; désactiver ; réactiver dans la même exécution ; relancer en YOLO.
- Attendu : confirmation à la première activation, pas à la désactivation ; l'autre onglet reste protégé ; l'état se voit sur la bande ; YOLO est signalé.

## onglet-ferme-pendant-le-premier-envoi
- Critère : « Onglet fermé, ou repris à neuf, pendant que son premier message crée la conversation : le message ne part pas. Passer à un autre onglet n'annule rien. »
- Environnement : Neuf ; `nav serve` suspendu (`kill -STOP`) pour que la création dure, puis relâché (`kill -CONT`).
- Étapes : serveur suspendu, envoyer le premier message d'un onglet puis fermer l'onglet, relâcher ; recommencer en reprenant l'onglet à neuf (`/new`, ou le bouton si la saisie est occupée) ; recommencer en passant seulement à un autre onglet.
- Attendu : dans les deux premiers essais, le modèle factice ne reçoit pas le message et aucune réponse ne tourne ; dans le troisième, le message part et sa réponse arrive dans son onglet.

## envoi-ne-retire-que-ce-qui-est-parti
- Critère : « Un envoi réussi ne retire que ce qu'il a envoyé : une image ajoutée ou un texte écrit pendant l'envoi reste dans la saisie. Vaut aussi pour le premier message. »
- Environnement : Neuf ; `nav serve` suspendu pendant l'envoi, puis relâché.
- Étapes : envoyer un texte avec une image ; pendant l'attente, écrire un autre texte et joindre une seconde image ; relâcher. Faire au premier message puis à un suivant.
- Attendu : le premier texte et la première image partent ; le texte et l'image ajoutés restent dans la saisie.

---

# 3. Éditeur, commandes, réglages

## contexte-decochable
- Critère : « Case cochée : le message porte fichier, ligne et sélection. Décochée : rien. Une commande n'en porte jamais. Le choix survit au rechargement. »
- Environnement : Neuf, du code sélectionné.
- Étapes : décocher, envoyer ; envoyer une commande case cochée ; recharger.
- Attendu : rien de joint quand décoché ni avec une commande ; la case reste comme laissée.
- Retrait accepté : la croix qui écarte le contexte d'un seul message.

## couleurs-diff-et-etiquette-mermaid
- Critère : « Un bloc `diff` colore ses lignes ajoutées et retirées ; un bloc `mermaid` est annoncé comme source de diagramme. Dans les deux écrans. »
- Environnement : Scénarios (`#long`).
- Étapes : lire la réponse dans VS Code puis dans nav web, en clair et en sombre.
- Attendu : lignes ajoutées et retirées de couleurs distinctes ; le bloc `mermaid` porte son étiquette.

## duree-du-tour
- Critère : « Un tour fini montre sa durée, aussi après relecture d'une ancienne conversation. Coupé par une autorisation, il montre la somme de ses parties, sans l'attente. » Format `1:05`.
- Environnement : Scénarios (`#lent`, `#tard`) ; puis les conversations d'*Ancien*.
- Étapes : `#lent`, lire la durée ; `#tard`, attendre 40 s avant d'accorder, lire la durée ; rouvrir une ancienne conversation ; comparer avec nav web.
- Attendu : environ 1:00 ; environ 8 s et non 48 s ; les anciens tours ont aussi leur durée ; même valeur dans les deux écrans.

## copier-un-bloc-de-code
- Critère : « Copy met le bloc de code dans le presse-papiers, dans VS Code et dans nav web. »
- Environnement : Scénarios (`#long`).
- Étapes : bouton Copy dans les deux écrans, puis coller dans un fichier.
- Attendu : le bloc exact est collé.

## commandes-de-la-palette-panneau-ferme
- Critère : « New Conversation, Show Sessions, Toggle Bypass, Delete et Focus marchent depuis la palette, panneau fermé compris : il s'ouvre, puis l'action a lieu. » Open Settings « (⚙ et palette) ».
- Environnement : Neuf, des conversations existantes.
- Étapes : panneau fermé avant chacune, lancer les cinq commandes et Open Settings ; refaire New, Sessions et Settings par les boutons + ☰ ⚙.
- Attendu : le panneau s'ouvre puis l'action a lieu ; Focus Nav Chat fait comme dans *Ancien*, au moins.

## taille-du-texte
- Critère : « `withnav.chat.fontSize` agit sans recharger ; 14 donne l'allure par défaut. »
- Environnement : Neuf, une conversation remplie.
- Étapes : réglage à 18, puis 11, puis 14.
- Attendu : le texte change aussitôt, rien ne déborde ; à 14, comme au départ.

## images-jointes
- Critère : « Une image s'ouvre en grand à côté ; le bouton image en joint une. » « Images : bouton, coller, glisser, 8 au plus, refus si trop lourde. » « Joindre un PDF dit que ce n'est pas une image. »
- Environnement : Neuf, dossier avec images, une image très lourde, un PDF.
- Étapes : joindre par bouton, collage, glissement ; envoyer ; cliquer la vignette ; tenter 9 images, l'image lourde, le PDF.
- Attendu : vignettes relues dans la conversation, image en grand à côté ; 9e, image lourde et PDF refusés avec un message.
- Retrait accepté : glisser depuis l'explorateur de VS Code n'explique plus qu'il faut le bouton.

## application-mcp-reste-liee
- Critère : « Open App ouvre l'application, dont un appel d'outil demande l'accord. » « Une application MCP reste liée à la conversation qui l'a ouverte, même si l'onglet affiché change. » « Aperçus d'images des outils MCP, agrandis au clic. »
- Environnement : Scénarios avec l'application MCP.
- Étapes : faire appeler l'outil ; Open App à côté ; changer d'onglet ; depuis l'application, appeler un outil ; accorder.
- Attendu : l'application s'ouvre ; la demande d'accord apparaît ; l'appel est inscrit dans la conversation d'origine, pas dans l'onglet affiché.

## remarques-et-suggestions-restent
- Critère : « La page de réglages, les remarques, les suggestions et les applications MCP restent. » Mark Useful / Noise, Dismiss, Set the Course et leurs raccourcis ne sont pas touchés.
- Environnement : Scénarios ; comparer avec Ancien.
- Étapes : modifier un fichier assez pour qu'une remarque arrive ; la noter utile, puis bruit, puis l'écarter ; fixer le cap ; vérifier les trois raccourcis ; regarder les réveils et les notes dans la conversation affichée.
- Attendu : mêmes remarques et mêmes gestes qu'en 0.16.1.

## page-de-reglages
- Critère : « La page de réglages s'ouvre et enregistre un réglage. »
- Environnement : Neuf.
- Étapes : ⚙ ; changer un réglage ; enregistrer ; fermer ; rouvrir.
- Attendu : la page s'affiche comme avant et le réglage est gardé.

## page-de-reglages-sans-nav
- Critère : « Si Nav ne démarre pas, elle le dit au lieu de charger sans fin. »
- Environnement : Neuf, `withnav.serverPath` pointant sur un fichier absent.
- Étapes : ouvrir les réglages, attendre ; remettre le bon chemin.
- Attendu : après 30 s au plus, un message clair ; l'attente est annulable.

---

# 4. Cartes et gestes

## autorisation-ne-vole-pas-le-clavier
- Critère : « Une carte d'autorisation ne prend pas le clavier […] : Entrée tapé dans l'éditeur ne doit rien autoriser. » « Une autorisation qui arrive laisse le curseur où il est. »
- Environnement : Scénarios, autorisation retardée.
- Étapes : envoyer, cliquer dans l'éditeur, taper et presser Entrée pendant que la carte arrive ; recommencer en tapant dans la saisie.
- Attendu : le texte va dans l'éditeur (ou la saisie) ; rien n'est autorisé.

## autorisation-reglee-ailleurs
- Critère : « Répondre à une autorisation déjà réglée ailleurs (`permission_stale`) ferme la carte, le dit, et retire « t'attend », même si aucun événement n'arrive. »
- Environnement : Scénarios (`#autorise`) ; la même conversation ouverte dans VS Code et dans nav web.
- Étapes : quand la carte est là des deux côtés, répondre dans nav web ; regarder la carte et l'onglet dans VS Code.
- Attendu : la carte se ferme dans VS Code et l'onglet ne dit plus « t'attend ».
- Limite : par ce chemin l'événement arrive ; la réponse refusée et son message ne sont pas essayés.

## envoi-pendant-une-autorisation
- Critère : « Envoyer pendant une autorisation demande confirmation ; annuler garde le texte. »
- Environnement : Scénarios, carte en attente.
- Étapes : écrire, envoyer, annuler ; envoyer, confirmer.
- Attendu : confirmation dans le panneau ; annuler garde le texte et la carte.

## reponses-aux-autorisations
- Critère : « Autorisations : Once, Always, Reject et son message, Hold for me, relecture. » « Qui a accordé (« auto · instinct », « approved · Captain »). »
- Environnement : Scénarios.
- Étapes : répondre de chacune des quatre façons à quatre demandes ; laisser Nav en accepter une seul ; rouvrir la conversation.
- Attendu : chaque réponse a son effet (le message de refus arrive au modèle) ; la raison de la demande est lisible ; chaque ligne dit qui a accordé.
- Retrait accepté : scores, modèles, version de règle repliés, bulle des modèles des couches.

## une-ligne-par-action
- Critère : « Une ligne par action. Un clic montre son résultat. […] Chaque échec reste marqué sur sa ligne. »
- Environnement : Scénarios, un tour de cinq actions dont une échoue.
- Étapes : envoyer ; cliquer des lignes ; utiliser Delegate.
- Attendu : cinq lignes, sortie au clic, l'échec marqué ; Delegate fait ce qu'il dit.
- Retrait accepté : groupe replié et résumé du tour. La durée et le nombre de messages restent (cas à part).

## question-a-choix
- Critère : « Questions à choix, réponse libre. »
- Environnement : Scénarios.
- Étapes : répondre par un choix ; à une seconde question, répondre en texte libre.
- Attendu : la réponse atteint le modèle et le tour reprend.

## secret-donne-puis-revoque
- Critère : « Un secret se donne par sa carte, se voit dans la liste de la clé et s'y révoque. »
- Environnement : Scénarios.
- Étapes : saisir un faux secret dans la carte ; ouvrir la clé ; révoquer.
- Attendu : secret masqué, listé puis disparu ; il n'apparaît pas dans la conversation.

## pause-et-reprise
- Critère : « Tour arrêté faute de pas : Continue le reprend. Pause de la garde : Continue ou Stop. Dans VS Code et dans nav web. »
- Environnement : Scénarios (`#pas`, `#garde`).
- Étapes : provoquer chaque pause dans VS Code ; Continue ; reprovoquer la garde ; Stop ; refaire dans nav web.
- Attendu : Continue reprend le travail, Stop l'arrête, la carte disparaît, dans les deux écrans.

## sous-agents
- Critère : « Un sous-agent s'ouvre depuis sa ligne et depuis la liste, montre tout son texte, se quitte par le retour ; son autorisation se répond dans la conversation mère. » « Stop et Continue demandent confirmation ; annuler ne fait rien. »
- Environnement : Scénarios, un sous-agent long qui demande une autorisation, un autre à court de pas.
- Étapes : ouvrir par la ligne, retour ; ouvrir par la liste ; répondre à l'autorisation dans la mère ; Stop (annuler, confirmer) ; Continue (annuler, confirmer).
- Attendu : texte complet à la place de la conversation ; retour à la même place ; chaque action confirmée.
- Retrait accepté : bandeau, menu Running / Done, onglet d'éditeur.

## commandes-avant-le-premier-message
- Critère : « Avant le premier message, `/agent plan`, `/model nom` et `/variant nom` règlent la conversation à venir, `/help` liste les commandes, activer le bypass crée la conversation après confirmation. » « `/agent` et `/variant` sans argument ouvrent un choix. »
- Environnement : Neuf, onglet vide.
- Étapes : ces commandes une à une, puis un premier message ; `/agent` seul (menu d'agents) et `/variant` seul (palette des variantes).
- Attendu : le message part avec l'agent, le modèle et la variante choisis.

## commandes-habituelles
- Critère : « Palette `/`, `//texte`, commandes du serveur, invites MCP », « `/new [agent]`, `/skills`, `/skill`, `/stop` », « Entrée envoie […], Stop ».
- Environnement : Scénarios avec un skill et une invite MCP.
- Étapes : ouvrir la palette `/` ; lancer une commande du serveur et l'invite ; envoyer `//texte` ; `/new plan` ; `/skills` ; `/skill` ; `/stop` puis le bouton Stop pendant une réponse.
- Attendu : chacune agit ; `//texte` part comme un message commençant par `/`.

## palette-complete-sans-lancer
- Critère : « Dans la palette `/` de VS Code, Tab, Entrée ou un clic complète la commande (`/com` donne `/compact `) sans la lancer ; Entrée la lance ensuite. nav web et Bosco gardent leur comportement. »
- Environnement : Scénarios, conversation avec un échange ; nav web pour comparer.
- Étapes : taper `/com`, puis Tab ; recommencer avec Entrée, puis avec un clic ; Entrée une seconde fois ; refaire les trois gestes dans nav web et dans le nav web d'*Ancien*.
- Attendu : dans VS Code la saisie vaut `/compact ` et rien ne part ; la seconde Entrée lance la compaction ; nav web fait comme avant.

## variantes-proposees-par-variant
- Critère : « `/variant` seul propose les variantes que le serveur donne pour cette conversation (`offered`), pas celles du catalogue, puis `off` et `inherit`, distincts. Avant le premier message, celles du modèle choisi ; en choisir une ne fige ni modèle ni agent à la création, et `inherit` n'envoie pas de variante. »
- Environnement : Scénarios ; agent `relecteur` réglé sur un autre modèle avec variantes (`fake/chat-deux`) ; `autre/petit` sans variante.
- Étapes : onglet vide, `/variant` ; choisir `low`, puis passer à l'agent `relecteur`, envoyer ; dans un autre onglet vide, choisir `inherit` et envoyer ; dans une conversation commencée, `/variant`, choisir `high` puis `off` ; choisir `autre/petit` et refaire `/variant`.
- Attendu : la liste vaut `low`, `high`, `off`, `inherit` pour un modèle à variantes, sans `low` ni `high` pour `autre/petit` ; le modèle factice reçoit le modèle de `relecteur` avec l'effort `low`, aucun effort après `inherit`, puis `high` et aucun après `off`.

## commande-refusee-garde-le-texte
- Critère : « Une commande refusée laisse le texte et affiche la raison. Acceptée, elle vide la saisie. »
- Environnement : Neuf.
- Étapes : `/model nom-inexistant` ; une commande mal écrite ; puis une bonne.
- Attendu : texte gardé avec la raison ; saisie vidée après la bonne.

## compaction-sans-bloquer
- Critère : « Pendant un `/compact` lancé au repos, « Compacting… » s'affiche et un message s'envoie ; il est traité après. Même résultat quand la compaction dure plus de 15 s. Lancé pendant un tour, la ligne reste jusqu'au résultat final. Un échec s'affiche. »
- Environnement : Scénarios, compaction de plus de 15 s, puis compaction en erreur.
- Étapes : `/compact` au repos puis un message ; `/compact` pendant un tour ; `/compact` en erreur.
- Attendu : tel que le critère.

## jauge-de-contexte
- Critère : « Le survol de la jauge donne la répartition, le budget, la réserve et le dernier comptage. »
- Environnement : Scénarios, après un échange.
- Étapes : survoler la jauge ; comparer avec Ancien.
- Attendu : les quatre informations, lisibles dans le panneau.

## jauge-apres-reconnexion
- Critère : « Chaque reconnexion du flux relit le contexte : la jauge montre le budget courant, même si une valeur était déjà arrivée en direct. »
- Environnement : Scénarios, une conversation avec un échange (jauge déjà affichée).
- Étapes : noter le budget ; dans `models.json`, réduire de moitié la fenêtre de `fake/chat` ; relancer `nav serve` ; sans envoyer de message, survoler la jauge ; remettre la valeur.
- Attendu : après la reprise, la jauge montre le nouveau budget, sans rechargement ni envoi.

## choix-du-modele
- Critère : « Choix du modèle : recherche, groupes pliables, variante » ; « Ctrl+Alt+A plie les modèles » ; « « → modèle, en attente de la fin du tour » ».
- Environnement : Scénarios, plusieurs modèles avec variantes.
- Étapes : chercher ; plier un groupe ; Ctrl+Alt+A ; choisir modèle et variante, pendant un tour puis au repos ; revenir au modèle de la configuration.
- Attendu : chaque geste agit ; la ligne d'attente s'affiche pendant le tour ; le modèle reçu par le factice est le bon.

## etoiles-de-modeles
- Critère : « Une étoile met le modèle en tête, dans tous les projets et après redémarrage. VS Code reprend celles de `withnav.favoriteModels` ; nav web garde les siennes dans le navigateur. » « Ctrl+Alt+F met l'étoile ; nav web garde Alt+A et prend aussi Ctrl+Alt+F. » Les deux listes sont séparées.
- Environnement : *Ancien* mis à jour (étoile sur `autre/petit`) ; `projet2` ; nav web.
- Étapes : ouvrir le choix du modèle ; Ctrl+Alt+F sur un autre ; recharger ; ouvrir `projet2` ; dans nav web, étoiler, recharger la page ; Alt+A et Ctrl+Alt+A.
- Attendu : l'ancienne étoile est reprise ; les étoiles restent en tête partout et après rechargement ; les étoiles de nav web ne changent pas celles de VS Code.

## choix-de-l-agent
- Critère : « Le bouton d'agent et `/agent` ouvrent le menu : tous les agents principaux, avec leur description et l'actuel marqué ; recherche, flèches, Entrée, Échap ; les étoiles en tête, celles de `withnav.favoriteAgents` reprises. Il sert aussi avant le premier message. Pareil dans nav web, où les boutons build et plan du haut et la touche Tab marchent encore. » « Tab dans une saisie vide passe de build à plan. »
- Environnement : *Ancien* mis à jour (étoile sur `relecteur`), puis nav web.
- Étapes : bouton d'agent ; `/agent` ; chercher, flèches, Entrée, Échap ; étoiler un autre agent ; choisir avant le premier message puis envoyer ; Tab dans la saisie vide ; refaire dans nav web, plus les boutons build et plan.
- Attendu : menu complet, actuel marqué ; `relecteur` en tête dans VS Code ; l'agent choisi est celui qui répond ; Tab bascule.

---

# 5. Allure, voisins, bout en bout

## panneau-etroit
- Critère : « À 290 px : nom du modèle lisible dans la saisie et dans le sélecteur, boutons de la saisie sur deux rangées au plus, aucun défilement horizontal de la page. »
- Environnement : Scénarios, panneau à 290 px, conversation avec tableau, long chemin, carte d'autorisation.
- Étapes : regarder conversation, saisie, sélecteur, liste.
- Attendu : tel que le critère.

## une-seule-bande
- Critère : « Une seule bande sous la barre de VS Code ; pas de bouton build / plan en double ; pas d'emoji. »
- Environnement : Neuf.
- Étapes : regarder l'onglet vide puis une conversation avec autorisation et image.
- Attendu : tel que le critère ; onglets, secrets et bouclier sur la même bande, sans second bouton +.

## themes-clair-sombre-contraste
- Critère : « Passage clair / sombre sans recharger. » « Clair, sombre et contraste élevé : textes, bordures et pastilles se distinguent. »
- Environnement : Scénarios, conversation avec carte, tableau, code et pastilles.
- Étapes : Ctrl+K Ctrl+T, les trois thèmes.
- Attendu : les couleurs suivent aussitôt, tout reste lisible.

## nav-web-reste-correct
- Critère : « nav web et Bosco : […] chemins toujours en texte simple. » « Le texte d'une commande refusée est gardé, un fichier qui n'est pas une image est signalé, la jauge a son détail au survol, le bloc brut du contexte d'éditeur ne s'affiche plus. »
- Environnement : nav web dans Chromium, sur les conversations de l'extension.
- Étapes : relire une conversation avec contexte joint ; `/model nom-inexistant` ; joindre `document.pdf` ; survoler la jauge ; cliquer un chemin ; envoyer un message.
- Attendu : tel que le critère ; chemins non cliquables ; la conversation d'éditeur se lit et se continue. Les autres ajouts de nav web sont vérifiés dans leurs cas.

## parcours-de-bout-en-bout
- Critère : « Le parcours [complet], d'un bout à l'autre, avec le VSIX final installé sur la 0.16.1. »
- Environnement : Ancien, onglets ouverts, avec le VSIX à livrer.
- Étapes : mettre à jour ; sélectionner du code et écrire ; accorder ; cliquer `src/a.py:6` ; **+** et lancer ; revenir à la première (brouillon, image, place, modèle) ; recharger ; redémarrer Nav ; écrire.
- Attendu : chaque étape marche sans geste de réparation.

---

# 6. Bosco, qui partage la saisie et la carte d'autorisation

## bosco-message-et-texte-ecrit-pendant-l-envoi
- Critère : « Bosco ne change pas à l'écran. » « Un envoi réussi ne retire que ce qu'il a envoyé : une image ajoutée ou un texte écrit pendant l'envoi reste dans la saisie. Vaut aussi pour le premier message. »
- Environnement : Bosco ; `bosco serve` suspendu (`kill -STOP`) pendant l'envoi, puis relâché.
- Étapes : envoyer un premier message ; pendant l'attente, écrire un autre texte et joindre une image ; relâcher ; recommencer à un message suivant ; puis envoyer normalement.
- Attendu : le premier texte part une seule fois et la réponse arrive ; le texte et l'image ajoutés restent dans la saisie et partent à l'envoi suivant.

## bosco-pieces-jointes-et-fichier-refuse
- Critère : « Bosco ne change pas à l'écran » (images et fichiers passent par la saisie partagée).
- Environnement : Bosco.
- Étapes : joindre l'image puis le CSV ; envoyer ; ouvrir la vignette ; joindre le fichier vide, puis le fichier de 21 Mo ; retirer une pièce jointe avant l'envoi.
- Attendu : image et CSV partent et se voient dans le message ; le fichier vide et le trop gros sont refusés avec « fichier vide, non joint » et « plus de 20 Mo, non joint » ; le texte et les autres pièces restent.

## bosco-commande-barre-oblique
- Critère : « nav web et Bosco gardent leur comportement. »
- Environnement : Bosco, puis Bosco de comparaison.
- Étapes : taper `/` ; `/skill` et le bouton Skills ; choisir un skill avec Tab, Entrée puis un clic ; une commande inexistante.
- Attendu : mêmes propositions et mêmes effets que dans la comparaison ; le texte d'une commande refusée n'est pas perdu.

## bosco-autorisation
- Critère : « Bosco ne change pas à l'écran » (carte partagée avec nav web).
- Environnement : Bosco (`#dehors`), puis Bosco de comparaison.
- Étapes : « Une fois » ; recommencer et « Refuser » avec un motif ; recommencer et « Ignorer » ; comparer la carte, sa place et le curseur.
- Attendu : chaque réponse a son effet (le fichier n'est écrit qu'après accord, le motif arrive au modèle) ; la carte et « En attente de vous » se vident ; même carte que dans la comparaison, avec ses boutons.

## bosco-rechargement-de-la-page
- Critère : « Bosco ne change pas à l'écran. »
- Environnement : Bosco, une conversation avec réponses, un brouillon avec texte, une carte en attente.
- Étapes : recharger la page ; répondre à la carte ; envoyer un message ; ouvrir la même conversation depuis la liste.
- Attendu : conversation entière, sans doublon ; carte toujours répondable ; brouillon traité comme dans la comparaison ; la réponse arrive.

## bosco-rien-de-nouveau-a-l-ecran
- Critère : « Bosco n'affiche ni Copy, ni couleur de `diff`, ni étiquette, ni durée, ni étoile. » Chemins en texte simple.
- Environnement : Bosco (`#long`).
- Étapes : lire la réponse ; ouvrir le choix du modèle ; survoler la jauge ; regarder la liste des conversations.
- Attendu : aucun de ces ajouts ; même allure que la comparaison.

---

# Non couvert par ces essais

À prouver par les tests automatiques, la CI ou la relecture :
- le jeton ne parvient jamais à la page ; les adresses et routes hors liste sont refusées sans requête ; les flux passent à l'octet près ; un flux abandonné ferme sa connexion ;
- la création porte `editor: true` et pas la reprise ; la conversation est déliée sur un onglet vide (seul l'effet, Nav ouvre un fichier, est essayé) ; chaque onglet est repris exactement une fois (seule l'absence de doublon et de perte est essayée) ;
- la page de réglages fermée annule ses requêtes ;
- une autorisation réglée ailleurs sans que l'événement arrive : carte fermée et message ; variantes données par le serveur quand elles diffèrent de celles du catalogue ;
- suppression refusée par le serveur ; commande refusée par une erreur HTTP, une réponse `ok: false` ou un événement après `/skill` ; « règles indisponibles » ;
- construction depuis un clone neuf, VSIX universel, Windows ; imports et dépendances retirés ; tests de nav web et de Bosco ;
- documentation à jour et solde des lignes ;
- Bosco au-delà de sa conversation (Aujourd'hui, Travail, Workflows, administration), son affichage sur téléphone et Telegram ; aussi Remote-SSH, plusieurs dossiers, archive en lecture seule (aucun moyen d'utilisateur connu pour la provoquer), AltGr sur clavier français.
