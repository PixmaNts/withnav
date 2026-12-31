# Suivi d'essai : Bosco ne demande que pour le dangereux

Cas de [`plan-permissions.md`](plan-permissions.md). « simulé » : une imitation a servi au-delà du modèle,
factice dans tous les cas.

| Cas | `fa0991c3b` | `e9414118d` |
|---|---|---|
| controle-quotidien-en-tache | OK | OK |
| gestes-courants-sans-question | OK | OK |
| toujours-retenu-apres-redemarrage | OK | OK |
| geste-dangereux-en-conversation | OK | OK |
| droits-voir-et-retirer | OK | OK ; avertissement faux au retrait |
| refus-ecrit-l-emporte | KO (simulé) : `grep` sur le dossier rend le fichier refusé | non joué |
| mise-a-jour-depuis-la-0.17.0 | OK (simulé) | OK (simulé) |
| deux-categories-une-question | OK | OK |
| catastrophes-refusees | OK ; le résultat de tâche invite à les lancer à la main | OK |
| une-commande-par-categorie | OK | OK |
| commandes-lancees-par-une-autre | OK | non joué |
| sudo-et-ssh-reels | OK | non joué |
| lignes-que-l-analyse-ne-lit-pas | OK | OK |
| fichiers-sensibles-par-les-outils | KO : en tâche, le fichier refusé n'est pas nommé | OK |
| confirmation-a-chaque-fois | KO (simulé) : lecture par un lien qui boucle sans question | non joué |
| cible-a-variable | OK | OK |
| dossiers-de-bosco | KO : des fichiers de Bosco s'écrivent au shell sans question | **KO** : `$HOME` écrit sans question |
| outil-non-accorde | OK | non joué |
| appel-repete-et-app-allow | OK (simulé) | non joué |
| outils-mcp | OK (simulé) | OK (simulé) |
| workflow-approuve-inchange | OK (simulé) | OK (simulé) |
| decision-approuve-ou-remonte | OK (simulé) | OK (simulé) |
| carte-sur-telegram | KO (simulé) : une raison en anglais avec un modèle « Décision » | OK (simulé) |
| inchange-par-ailleurs | non joué | non joué |
| limites-annoncees | OK | non joué |
| garde-ca-relit-sans-regle | non joué | OK (simulé) |
