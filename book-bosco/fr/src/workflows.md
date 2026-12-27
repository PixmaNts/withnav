# Workflows et déclencheurs

Un **workflow** est une suite d’étapes écrite d’avance, acceptée par vous et rejouée à l’identique. Chaque passage est une **exécution**. Un **déclencheur** est ce qui la fait partir.

Pour en créer un, dites à Bosco quoi faire et quand, puis [acceptez la proposition](first-workflow.md).

## Choisir le déclencheur

| Déclencheur | Exemple de demande | À préparer |
|---|---|---|
| Un horaire répété | « chaque lundi à 9 h » | rien |
| Une date | « le 12 janvier à 8 h » | rien |
| Une tâche terminée | « quand je termine la tâche Payer la taxe » | la tâche doit exister |
| Une source | « quand ce flux météo publie une alerte » | une source à accepter |
| Une note de vous | « quand je t’envoie une note pour ce workflow » | un droit à cocher |
| Un programme de la machine | « quand mon script de sauvegarde finit » | une source webhook |

### Un horaire répété

Au plus un passage par minute. Dites quoi faire des départs manqués pendant un arrêt de Bosco :

- un seul rattrapage au retour, le choix par défaut ;
- tous, jusqu’à 24 ;
- aucun.

### Une date

Dans 366 jours au plus, et la proposition doit être acceptée avant l’heure prévue. Si Bosco est arrêté à ce moment-là, le workflow part une fois à son retour.

### Une tâche terminée

Un seul passage, quand vous terminez cette tâche. Si vous modifiez la tâche entre-temps, demandez une nouvelle version.

### Une source

Une **source** est une adresse web publique, relue régulièrement ; une adresse de votre réseau local est refusée. Chaque nouveauté lance le workflow.

1. Donnez l’adresse et la fréquence à Bosco.
2. Acceptez la source : « Ce qu’elle peut faire » montre l’adresse exacte.
3. Demandez le workflow qui réagit à cette source, puis acceptez-le.

L’adresse commence par `https://`, répond en JSON et ne demande aucune clé. « Sources HTTP », dans « Workflows », dit si la dernière lecture a réussi et permet d’arrêter la source.

### Une note de vous

Bosco n’a pas ce droit au départ. Dans « Personas », ouvrez Bosco, puis dans « Droits (outils) », « Notes vers un workflow », cochez `workflow_run_note` et enregistrez. Écrivez ensuite votre note et dites à quel workflow l’envoyer.

### Un programme de la machine

Une **source webhook** laisse un programme de la même machine donner le signal, sans aucune donnée. Il n’y en a qu’une à la fois.

1. Ouvrez « Administration », « Réglages », « Source webhook ».
2. Dans « Identifiant du nouveau workflow », écrivez un nom qui n’existe pas encore, puis « Créer la source ».
3. Copiez le jeton. Il ne sera plus affiché.
4. Demandez à Bosco le workflow sous ce nom, et acceptez-le.

« Comment l’appeler » donne la commande à mettre dans votre programme. Un `id` déjà reçu ne lance rien.

Ce déclencheur ne marche que si Bosco écoute sur `127.0.0.1`, sans adresse publique.

## Ce qu’accepter un workflow lui permet

La proposition le dit avant votre clic.

- **Lire les sites publics écrits dans le workflow**, comme la page météo de votre ville. Un autre site, un site calculé à partir d’une donnée ou une adresse de votre réseau demande une règle.
- **Vous écrire sur Telegram**, seulement si elle l’annonce. Sinon ses questions attendent dans « Aujourd’hui ».
- **Appeler un outil** d’un serveur MCP : il faut aussi une règle. Autorisez d’abord cet outil, pour le même persona, avec « Toujours autoriser » dans une conversation. Sans règle, l’étape échoue et dit pourquoi.
- **Faire travailler un persona**, avec les outils listés.

Un workflow ne s’arrête pour une question que là où il l’a prévu. Voir [répondre à un workflow](answering.md#répondre-à-un-workflow).

## Le piloter

Tout est sur sa page, dans « Workflows ».

| Vous voulez | Commande |
|---|---|
| Le lancer tout de suite | « Lancer maintenant », pour un workflow programmé. Le prochain départ ne change pas |
| Le suspendre | « Mettre en pause », puis « Reprendre » |
| Ne plus l’utiliser | « Retirer ce workflow… », puis « Remettre en service… » |
| Arrêter un passage | « Exécutions », ouvrez la ligne, « Annuler cette exécution… » |
| Retrouver une version | « Versions », « Revenir à cette version », puis acceptez la proposition |
| Le changer | « Modifier avec Bosco » |

- La pause n’arrête pas ce qui a commencé. La page dit quels départs manqués partiront à la reprise.
- Le retrait ne rattrape rien au retour.
- L’annulation ne défait pas ce qu’un outil a déjà fait.
- Un workflow ne se supprime pas : retirez-le.
- L’ancienne version reste en service tant que vous n’avez pas accepté la nouvelle.

## Comprendre un échec

Ouvrez « Exécutions », puis la ligne « Échouée » : la dernière étape du « Chemin » donne la raison. Il n’y a pas de nouvel essai : le workflow repart à son prochain départ.

**Un service en panne** (adresse introuvable, réponse trop lente, serveur MCP non connecté) arrête l’exécution sans compter contre le workflow. « En panne », dans « Aujourd’hui », le signale.

**Après trois échecs de suite**, le workflow passe à « Invalide » et ne part plus :

1. Corrigez la cause : page déplacée, clé expirée.
2. Cliquez sur « Modifier avec Bosco » et demandez une version corrigée.
3. Acceptez-la. Le compte repart de zéro.

## Limiter et conserver

- Demandez à Bosco : `limite ce workflow à 5 exécutions par jour`. Ensuite, les départs sont ignorés jusqu’à minuit.
- Le détail d’une exécution est effacé 30 jours après sa fin ; la ligne reste. « Administration », « Réglages », « Conservation ».

Suite : [apps](apps.md).
