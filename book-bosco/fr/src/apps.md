# Apps

Une **app** est un petit programme à vous, avec ses données : un budget tiré de vos relevés, un carnet du jardin, une météo du matin. Elle a une **page**, un **widget** dans « Aujourd’hui », les deux ou aucun. Bosco l’écrit et l’essaie, vous l’approuvez.

## Demander une app

1. Dans une conversation avec Bosco, dites ce que vous voulez voir et avec quoi. Joignez un vrai fichier s’il en faut un :

   > Je voudrais une app budget. Chaque mois je te donne le relevé de mon compte, et je vois mes dépenses par catégorie. Voici novembre.

2. Répondez à ses questions.

**Rien n’est en service pendant qu’il l’écrit.** Avant de joindre un site nouveau avec vos données, d’utiliser un outil ou de les faire lire par le modèle d’un autre persona, l’essai vous le demande, une fois par site ou par outil.

## Lire la proposition et accepter

L’app se propose dans la conversation et dans « Aujourd’hui ». On l’accepte **dans la page seulement** ; Telegram l’annonce avec un lien.

1. Lisez « Vos données et l’extérieur », s’il y en a.
2. Regardez « Ce que vous verrez », calculé avec vos vraies données quand c’est possible.
3. Lisez « Ce qu’elle peut faire ». Ces phrases sont écrites par Bosco ; tout le reste lui est refusé.
4. Cliquez :

| Bouton | Effet |
|---|---|
| « Approuver, avec les données déjà lues » | Vous ne redonnez pas vos fichiers |
| « Approuver, sans les données déjà lues » | La page commence vide |
| « Approuver » | Quand il n’y a pas de choix à faire sur les données |
| « Écarter » | Rien ne change |

La proposition n’expire pas.

## S’en servir

Vos apps sont dans la barre « Apps », à part des vues, ou sous l’onglet « Apps » sur un téléphone.

- **Touchez** un mois, une barre ou une ligne en couleur pour voir le détail.
- **Déposez** un fichier sur la page si elle en lit : 3 Mo pour un CSV ou un texte, 10 Mo pour un PDF ou un tableur, qu’un outil MCP doit savoir lire.
- **Un bouton** demande ce qui manque. « Ajouter à mes tâches » montre le titre et l’échéance avant de créer la tâche.
- **Un bouton qui agit à l’extérieur** montre d’abord [« Envoyer ? »](answering.md#répondre-à--envoyer--). Si la réponse se perd, Bosco affiche « Résultat inconnu » et ne renvoie jamais seul : vérifiez à l’arrivée.

« Organiser » range la barre : dossiers, ordre, icônes, couleurs.

## Les déclencheurs d’une app

Une app peut collecter quelque chose à l’heure dite : les prévisions de la semaine, les nouvelles factures. Demandez-le à Bosco ; la proposition dit quand elle part, quel modèle lit la collecte et combien d’appels par jour au plus.

Sur sa page, « Déclencheurs » montre le dernier passage, le prochain et ce qui n’a pas marché.

- « Lancer maintenant » le lance tout de suite.
- « Mettre en pause » et « Reprendre ». Ce qui est manqué pendant la pause n’est pas rattrapé.
- **Si le modèle est en panne**, la page garde les titres bruts et dit la raison. Cliquez sur « Lancer maintenant » quand il revient.

Un déclencheur peut aussi vous envoyer un court message, sur « Aujourd’hui » et sur Telegram. La proposition le dit. « Ne plus recevoir ses messages » le coupe.

## La changer, revenir, retirer

- « Modifier avec Bosco » : dites ce qui ne va pas, par exemple `mets les restaurants à part`. Une proposition montre la différence, les droits en plus et les lignes de données retirées ou modifiées. **Lisez les lignes retirées avant d’accepter.**
- En bas de la page, « Gérer cette app » :
  - « Y revenir » propose une version d’avant ;
  - « Retirer cette app » propose de la retirer, avec « Retirer, garder ses données de côté » ou « Retirer et effacer ses données » ;
  - « Ses données » se téléchargent en SQLite, ou table par table en CSV.

### Reprendre des données de côté

« Administration », « Données de côté » liste les données des apps retirées. Vous pouvez les télécharger ou les effacer.

Pour les reprendre, **remettez l’app** : « Remettre l’app avec ces données » prépare une proposition avec « Approuver, avec les données mises de côté » ou « Approuver, en repartant de zéro ». Une app déjà en service ne change pas de données.

## Si elle ne marche plus

Une app cassée est suspendue, et « Aujourd’hui » dit pourquoi ; le reste de Bosco continue. Réparez la cause puis cliquez sur « Regarder de nouveau », ou demandez à Bosco.

## Avec un workflow

Pour un travail qui revient et demande du jugement (une sélection d’annonces), demandez les trois ensemble : un persona qui choisit, un [workflow](workflows.md) qui le lance, une app qui garde et montre. La proposition du workflow dit quelle app il lit et s’il y écrit.

## Une page écrite par elle

Pour un curseur ou un filtre, une app peut apporter sa propre page HTML. La proposition prévient : cette page reçoit les données et ce que vous y tapez, et pourrait les envoyer ailleurs.

- Bosco l’encadre et écrit « N’y tapez jamais un mot de passe ».
- « Voir sans mise en page » revient à l’affichage de Bosco, « Toujours sans mise en page » le retient.
- Une page bloquée peut figer l’onglet, surtout dans Firefox : fermez le navigateur et rouvrez-le.

## Écrire la vôtre

Une app est un dossier : `app.toml`, `main.py`, `schema.sql` si elle garde des données, des essais dans `tests/`. Le mode d’emploi que suit Bosco, avec un exemple entier, est dans sa configuration : `personas/bosco/.agents/skills/app-authoring/SKILL.md`.

```sh
bosco app check ~/jardin
bosco app propose ~/jardin --sentence "Suit mes plantes."
```

Ajoutez `--home` et le dossier de Bosco après `bosco` s’il n’est pas à sa place par défaut. La proposition vous attend comme les autres.

Suite : [Telegram](telegram.md).
