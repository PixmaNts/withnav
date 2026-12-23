# Ajouter une page à vous : les extensions

Une extension ajoute à Bosco une page, une carte sur Aujourd’hui, ou les deux : un budget tiré de vos relevés, une liste de plantes, un suivi. Vous la décrivez avec vos mots, le Coordinateur l’écrit et l’essaie, vous l’approuvez.

## Demander

1. Ouvrez une conversation avec le Coordinateur.
2. Dites ce que vous voulez voir et avec quoi. Joignez un vrai fichier s’il en faut un :

   > Je voudrais une page budget. Chaque mois je te donne le relevé de mon compte, et je vois mes dépenses par catégorie. Voici novembre.

3. Répondez à ses questions, s’il en a.

Il regarde vos fichiers et les sites utiles, écrit l’extension, puis l’essaie. Cela peut prendre quelques minutes. **Rien n’est en service pendant ce temps.**

S’il doit joindre un appareil de votre réseau, ou présenter un de vos secrets, avant que vous ayez approuvé, Bosco vous le demande à chaque fois.

## Lire la carte et approuver

La carte s’affiche sur Aujourd’hui et sur Telegram. Elle montre :

- ce que vous verrez, calculé avec vos vraies données ;
- un chiffre à comparer avec ce que vous savez déjà, comme le total de votre banque. Le Coordinateur le choisit, Bosco vérifie que la page l’affiche ;
- ce que l’extension peut faire, en phrases écrites par Bosco. Tout le reste lui est refusé.

**Comparez le chiffre avant d’approuver.** S’il est faux, dites-le au Coordinateur : une nouvelle carte remplace la première.

Trois réponses sont possibles la première fois :

- « Approuver, avec les données déjà lues » : vous ne redonnez pas vos fichiers ;
- « Approuver, sans aucune donnée » : la page commence vide ;
- « Refuser » : rien ne change.

La carte attend sept jours.

## S’en servir

La page est dans la barre, ou sous « Plus » sur un téléphone.

- **Touchez** un mois, une barre ou une ligne en couleur pour en voir le détail. « Retour » ramène à la page.
- **Déposez** un fichier n’importe où sur la page si elle en lit. Le même fichier donné deux fois ne doit pas compter double : c’est au Coordinateur d’y veiller, et la carte montre ses essais.
- **Cliquez** sur un bouton : si une information manque, Bosco vous la demande.

Vous pouvez aussi donner le fichier au Coordinateur, ou lui poser une question : il ouvre l’extension pour répondre.

## La changer

Dites au Coordinateur ce qui ne va pas : « mets les restaurants à part ». Une carte montre la différence, et les droits en plus s’il y en a. Vos données restent, et une copie en est gardée.

## Revenir, retirer, réparer

En bas de sa page, ouvrez « Gérer cette extension ».

- **Y revenir** prépare une carte pour une version d’avant. Si cette version ne connaît pas la forme actuelle des données, la carte dit ce que vous perdriez de vue. Les données d’aujourd’hui sont mises de côté, pas effacées.
- **Retirer cette extension** prépare une carte qui vous demande si les données sont gardées de côté ou effacées.
- **Ses données** se téléchargent en SQLite, ou table par table en CSV.

Une extension qui ne marche plus est suspendue, et Aujourd’hui dit pourquoi. Le reste de Bosco continue. Cliquez sur « Regarder de nouveau » une fois la cause réparée, ou demandez au Coordinateur.

## Ce qu’elle ne fait pas encore

- Elle ne part pas toute seule à une heure donnée. Sa page se recalcule quand vous l’ouvrez.
- Elle n’envoie et ne commande rien à l’extérieur.
- Elle ne lit pas les PDF : donnez le CSV du même relevé.

## Écrire la vôtre

Une extension est un dossier : `extension.toml`, `main.py`, `schema.sql` si elle garde des données, et des essais dans `tests/`. Le guide que suit le Coordinateur, avec un exemple entier, est dans la configuration de Bosco : `personas/coordinator/.agents/skills/extension-authoring/SKILL.md`.

Vérifiez votre dossier :

```sh
bosco ext check ~/jardin
```

Puis proposez-le au Bosco qui tourne. La même carte vous attend :

```sh
bosco ext propose ~/jardin --sentence "Suit mes plantes."
```

Ajoutez `--home` et le dossier de Bosco après `bosco` si vous l’avez installé ailleurs que par défaut.

Suite : [suivre les tâches](tasks.md).
