# Suivi d'essai : Bosco ne demande que pour le dangereux

Cas de [`plan-permissions.md`](plan-permissions.md). « simulé » : une imitation a servi au-delà du modèle,
factice dans tous les cas.

| Cas | `fa0991c3b` |
|---|---|
| controle-quotidien-en-tache | OK |
| gestes-courants-sans-question | OK |
| toujours-retenu-apres-redemarrage | OK |
| geste-dangereux-en-conversation | OK |
| droits-voir-et-retirer | OK |
| refus-ecrit-l-emporte | KO (simulé) : `grep` sur le dossier rend le fichier refusé |
| mise-a-jour-depuis-la-0.17.0 | OK (simulé) |
| deux-categories-une-question | OK |
| catastrophes-refusees | OK ; le résultat de tâche invite à les lancer à la main |
| une-commande-par-categorie | OK |
| commandes-lancees-par-une-autre | OK |
| sudo-et-ssh-reels | OK |
| lignes-que-l-analyse-ne-lit-pas | OK |
| fichiers-sensibles-par-les-outils | KO : en tâche, le fichier refusé n'est pas nommé |
| confirmation-a-chaque-fois | KO (simulé) : lecture par un lien qui boucle sans question |
| cible-a-variable | OK |
| dossiers-de-bosco | KO : des fichiers de Bosco s'écrivent au shell sans question |
| outil-non-accorde | OK |
| appel-repete-et-app-allow | OK (simulé) |
| outils-mcp | OK (simulé) |
| workflow-approuve-inchange | OK (simulé) |
| decision-approuve-ou-remonte | OK (simulé) |
| carte-sur-telegram | KO (simulé) : une raison en anglais avec un modèle « Décision » |
| inchange-par-ailleurs | non joué |
| limites-annoncees | OK |
