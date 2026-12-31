# Suivi d'essai : Bosco ne demande que pour le dangereux

Cas de [`plan-permissions.md`](plan-permissions.md). « simulé » : une imitation a servi au-delà du modèle,
factice dans tous les cas.

| Cas | `fa0991c3b` | `e9414118d` | `12fb01bf3` | `364388eb4` | `1f2acf503` |
|---|---|---|---|---|---|
| controle-quotidien-en-tache | OK | OK | OK | non joué | OK (simulé, tâche programmée après mise à jour) |
| gestes-courants-sans-question | OK | OK | OK | OK | OK |
| toujours-retenu-apres-redemarrage | OK | OK | OK | OK (même conversation seulement) | OK |
| geste-dangereux-en-conversation | OK | OK | OK | OK (une fois seulement) | OK |
| droits-voir-et-retirer | OK | OK ; avertissement faux au retrait | OK | non joué | non joué |
| refus-ecrit-l-emporte | KO (simulé) : `grep` sur le dossier rend le fichier refusé | non joué | non joué | non joué | non joué |
| mise-a-jour-depuis-la-0.17.0 | OK (simulé) | OK (simulé) | OK (simulé) | non joué | OK (simulé) |
| deux-categories-une-question | OK | OK | OK | non joué | OK |
| catastrophes-refusees | OK ; le résultat de tâche invite à les lancer à la main | OK | non joué | non joué | non joué |
| une-commande-par-categorie | OK | OK | OK (`dd` seulement) | non joué | non joué |
| commandes-lancees-par-une-autre | OK | non joué | non joué | non joué | non joué |
| sudo-et-ssh-reels | OK | non joué | non joué | non joué | non joué |
| lignes-que-l-analyse-ne-lit-pas | OK | OK | non joué | non joué | non joué |
| fichiers-sensibles-par-les-outils | KO : en tâche, le fichier refusé n'est pas nommé | OK | non joué | non joué | non joué |
| confirmation-a-chaque-fois | KO (simulé) : lecture par un lien qui boucle sans question | non joué | OK (`dd` seulement) | non joué | non joué |
| cible-a-variable | OK | OK | non joué | non joué | non joué |
| dossiers-de-bosco | KO : des fichiers de Bosco s'écrivent au shell sans question | **KO** : `$HOME` écrit sans question | OK (simulé) | **KO** : après `cd`, `2>&1` demande | OK (les trois formes rejouées) |
| outil-non-accorde | OK | non joué | non joué | non joué | non joué |
| appel-repete-et-app-allow | OK (simulé) | non joué | non joué | non joué | non joué |
| outils-mcp | OK (simulé) | OK (simulé) | non joué | non joué | non joué |
| workflow-approuve-inchange | OK (simulé) | OK (simulé) | OK (simulé, mise à jour seulement) | non joué | non joué |
| decision-approuve-ou-remonte | OK (simulé) | OK (simulé) | non joué | non joué | non joué |
| carte-sur-telegram | KO (simulé) : une raison en anglais avec un modèle « Décision » | OK (simulé) | non joué | non joué | non joué |
| inchange-par-ailleurs | non joué | non joué | non joué | non joué | non joué |
| limites-annoncees | OK | non joué | non joué | non joué | non joué |
| garde-ca-relit-sans-regle | non joué | OK (simulé) | non joué | non joué | non joué |
| git-init-dans-un-dossier-de-persona | non joué | non joué | OK | non joué | non joué |
