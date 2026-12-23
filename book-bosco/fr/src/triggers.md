# Choisir ce qui lance un workflow

Dites au Coordinateur quand le workflow doit partir. Voici ce qu’il sait faire.

| Départ | Exemple de demande | À préparer |
|---|---|---|
| Un horaire répété | chaque lundi à 9 h | rien |
| Une date précise | le 12 janvier à 8 h | rien |
| Une tâche terminée | quand je termine la tâche Signer le bail | la tâche doit exister |
| Un flux public | quand ce flux publie un nouvel élément | une source à approuver |
| Une note de vous | quand je t’envoie une note pour ce workflow | un droit à cocher |
| Un programme de la machine | quand mon script de sauvegarde finit | une source webhook |

## Un horaire répété

L’intervalle le plus court est d’une minute. Dites ce qu’il faut faire des départs manqués pendant un arrêt de Bosco :

- un seul rattrapage au retour, le choix par défaut ;
- tous, jusqu’à 24 ;
- aucun.

## Une date précise

La date doit être dans 366 jours au plus. La carte doit être approuvée avant l’heure prévue. Si Bosco est arrêté à ce moment-là, le workflow part une fois à son retour.

## Une tâche terminée

Le workflow part une seule fois, quand vous terminez cette tâche. Si vous modifiez la tâche entre-temps, le départ est perdu : demandez une nouvelle version.

## Un flux public

Une **source HTTP** lit une adresse web publique à intervalle régulier. Chaque nouvel élément lance le workflow.

1. Donnez l’adresse et la fréquence au Coordinateur.
2. Approuvez la carte « nouvelle source ». « Ce qu’elle peut faire » montre l’adresse exacte.
3. Demandez le workflow qui réagit à cette source, puis approuvez sa carte.

L’adresse doit commencer par `https://`, répondre en JSON et ne demander aucune clé. Une adresse de votre réseau est refusée. La première lecture traite aussi l’élément déjà publié.

« Sources HTTP », dans « Workflows », dit si la dernière lecture a réussi. Après trois échecs de suite, « Aujourd’hui » montre la source dans « En panne » et Telegram vous le dit une fois, avec la raison. « Arrêter » met fin à la source.

## Une note de vous

Ce départ demande un droit que le Coordinateur n’a pas au début :

1. Ouvrez « Personas », puis Coordinateur.
2. Dans « Droits (outils) », trouvez « Notes vers un workflow » et cochez `workflow_run_note`.
3. Cliquez sur « Enregistrer ».
4. Ouvrez une nouvelle conversation : une conversation déjà commencée garde ses anciens droits.

Écrivez ensuite votre note et dites à quel workflow l’envoyer.

## Un programme de la machine

Une **source webhook** laisse un programme de la même machine réveiller un workflow. Elle ne transmet aucune donnée, seulement le signal. Il n’y en a qu’une à la fois.

1. Ouvrez « Administration », « Réglages », puis « Source webhook ».
2. Dans « Identifiant du nouveau workflow », écrivez un nom qui n’existe pas encore.
3. Cliquez sur « Créer la source ».
4. Copiez le jeton. Il ne sera plus affiché.
5. Envoyez au Coordinateur la phrase que la page vous donne, en ajoutant ce que le workflow doit faire.
6. Approuvez la carte.

« Comment l’appeler » donne la commande à mettre dans votre programme. Donnez un `id` différent à chaque envoi : un `id` déjà reçu ne lance rien.

Ce départ ne marche que si Bosco écoute sur `127.0.0.1`, sans `--public-origin`.

Suite : [répondre, corriger, arrêter un workflow](control-workflows.md).
