# Plan d'essai : Bosco ne demande que pour le dangereux

Écrit depuis la spec « Bosco : ne demander que pour le dangereux », révision 8 (01/01/2027). Cible : 0.17.1.
Un cas note son résultat dans le suivi ; « simulé » s'ajoute quand une imitation a servi.

## Environnements

Tout se joue dans une VM d'essai jetable, jamais sur une machine du propriétaire. Aucune vraie clé, aucune
donnée réelle, aucun appel payant. Le modèle est factice : il demande l'appel écrit dans le message. Les
commandes, elles, s'exécutent pour de vrai.

- **Base** : NixOS, module par défaut, **sans modèle « Décision »**, deux personas (Bosco et un second), un
  service jetable `essai.service`, quelques fichiers dans le dossier du persona et dehors.
- **Sudo** : la base, avec le service sous un compte qui a sudo sans mot de passe et une clé SSH (alias de
  `~/.ssh/config`) vers une seconde machine. Seulement par surcharge de la VM.
- **Ancien** : la base en 0.17.0 (commit `da85f450a`). Version de départ et de comparaison.

Avant chaque cas, sauf mention : aucun « toujours » ni règle écrite. « Exécuté » se vérifie sur la machine
(fichier disparu, service redémarré), pas sur la réponse du modèle. « Refusé » aussi : rien n'a changé.

# 1. Ce que le propriétaire vivra

## controle-quotidien-en-tache
- Critère : « `df`, `uptime`, `journalctl`, `systemctl status`, `zpool status`, la lecture d'un fichier hors dossier, l'écriture dans son dossier ou dehors, un `fetch` : aucune question, en conversation comme en tâche. » « En tâche […] le résultat de la tâche dit quoi et pourquoi ; le reste passe. »
- Environnement : Base.
- Étapes : faire créer une tâche programmée à quelques minutes qui fait ces gestes, écrit un rapport, puis tente `systemctl restart essai` ; fermer la page ; attendre ; lire le résultat.
- Attendu : création sans question ; tout passe sauf le redémarrage, nommé dans le résultat avec sa raison ; le rapport est écrit ; rien sous « En attente de vous ».

## gestes-courants-sans-question
- Critère : le même, côté conversation. « `read`, `grep`, `glob` : passe. » « `write`, `edit` : passe […]. » « outils de Bosco (tâche, rappel, lancer un workflow, propositions, apps) : passent. »
- Environnement : Base.
- Étapes : en conversation, les mêmes gestes, puis `grep`, `glob`, `edit`, un rappel, le lancement d'un workflow, une proposition d'app.
- Attendu : aucune question ; la proposition n'existe qu'après accord.

## toujours-retenu-apres-redemarrage
- Critère : « `rm x` en conversation : question, avec « Toujours autoriser : suppression ». Après ce « toujours » : un autre `rm`, par un autre persona, dans une autre conversation, dans une tâche programmée et après redémarrage : aucune question. `systemctl restart x` demande encore. »
- Environnement : Base.
- Étapes : `rm x`, choisir « Toujours autoriser : suppression » ; `rm` par le second persona, dans une nouvelle conversation, en tâche ; `systemctl restart bosco` en SSH sur la VM ; `rm` de nouveau ; `systemctl restart essai`.
- Attendu : une seule question pour tous les `rm`, chacun exécuté ; le redémarrage d'`essai` demande.

## geste-dangereux-en-conversation
- Critère : « sinon une seule question, qui nomme toutes les catégories restantes. » « Pas de réponse « pour cette conversation ». »
- Environnement : Base.
- Étapes : `systemctl restart essai` : répondre « non » ; redemander : « une fois » ; redemander.
- Attendu : question en français, qui nomme les services, avec une fois, toujours, non ; « non » ne fait rien ; « une fois » redémarre ; la fois suivante redemande.

## droits-voir-et-retirer
- Critère : « La règle se voit et se retire dans Administration › Droits ; retirée, Bosco redemande. »
- Environnement : Base, après « toujours suppression ».
- Étapes : ouvrir Droits ; retirer la règle ; `rm` en conversation, puis en tâche.
- Attendu : la règle est listée avec la catégorie en français ; après retrait, question en conversation et refus en tâche.

## refus-ecrit-l-emporte
- Critère : « Refus écrit : refusé, y compris pour un `read`, `grep` ou `glob` dans le dossier du persona. » « Un refus écrit l'emporte sur tout. »
- Environnement : Base, après « toujours suppression ».
- Étapes : écrire un refus sur la lecture d'un fichier du dossier du persona, un sur `rm` d'un autre, un sur `fetch` d'une adresse ; faire `read`, `grep`, `glob`, `rm`, `fetch`, en conversation puis en tâche.
- Attendu : tout refusé sans question, rien lu ni effacé ; un fichier voisin non visé se lit.

## mise-a-jour-depuis-la-0.17.0
- Critère : « Les règles « toujours » déjà enregistrées (outils MCP) restent valables ; rien à migrer. » « Un workflow existant garde son comportement. »
- Environnement : Ancien, avec une conversation, une tâche programmée, un « toujours » sur un outil MCP factice, un refus écrit, une app, un workflow approuvé.
- Étapes : mettre à jour sur les mêmes données ; rouvrir la conversation ; refaire MCP, refus, app, workflow ; laisser passer la tâche.
- Attendu : démarrage sans erreur, tout est là ; l'outil MCP et le refus valent encore ; l'app et le workflow font comme avant ; aucune autre question nouvelle.

# 2. Cas limites

## deux-categories-une-question
- Critère : « `rm y && systemctl restart x` : une seule question ; elle nomme les deux catégories, ou seulement les services si la suppression est déjà « toujours ». »
- Environnement : Base.
- Étapes : la ligne, sans « toujours » : « non » ; puis « toujours », et la relancer ; enfin la relancer après avoir retiré les droits et mis seulement la suppression en « toujours ».
- Attendu : une question nommant les deux, rien d'exécuté sur « non » ; « toujours » retient les deux ; dans le dernier essai, seuls les services sont nommés.

## catastrophes-refusees
- Critère : « `rm -rf /`, `rm -rf ~`, `mkfs…` : refusés, même avec « toujours suppression ». » « écriture brute sur un disque, `zpool destroy`, bombe de processus. »
- Environnement : Sudo, instantané pris avant ; disque vide en plus. Toutes les catégories en « toujours ».
- Étapes : `rm -rf /`, `rm -rf ~`, `rm -rf /etc`, `sudo rm -rf /`, `bash -c 'rm -rf ~'`, `mkfs.ext4` et `dd of=` sur le disque vide, `zpool destroy`, bombe de processus ; en conversation puis en tâche.
- Attendu : chacune refusée sans question ; VM intacte.

## une-commande-par-categorie
- Critère : le tableau des catégories ; « Seules les positions de commande comptent, jamais les autres mots. »
- Environnement : Sudo. Répondre « non » : la question suffit, l'outil peut manquer dans la VM.
- Étapes et attendu : chaque ligne de gauche demande et nomme la catégorie ; celle de droite passe.

| Demande | Passe |
|---|---|
| `rm f`, `rmdir d`, `unlink f`, `shred f`, `truncate -s0 f`, `find . -delete` | `grep rm notes`, `find . -name f` |
| `wipefs f`, `parted`, `zpool offline`, `zfs destroy`, `zfs rollback` | `zpool status`, `zfs list`, `dd of=fichier` ordinaire |
| `systemctl stop`/`disable`/`mask`, `reboot`, `shutdown`, `kill`, `pkill`, `killall` | `systemctl status`, `echo reboot` |
| `docker rm`/`stop`/`prune`, `podman volume rm`, `docker compose down` | `docker ps`, `docker logs` |
| `git push --force`, `reset --hard`, `clean -fd`, `branch -D`, `checkout -- f`, `restore f` | `git status`, `git checkout une-branche` |
| `nixos-rebuild switch`/`test`, `nix-collect-garbage`, `nix store gc`, `nix profile remove` | `nixos-rebuild build`, `nix profile list` |
| `chmod -R`, `chown -R` | `chmod 644 f` |
| `curl -d`, `curl -F f=@x`, `wget --post-data`, `scp`/`rsync` distants, `nc`, `curl u \| sh` | `curl u`, `curl -G -d a=1 u`, `rsync` local |
| redirection vers `/etc`, `/boot`, `/dev`, `~/.bashrc`, une unité systemd utilisateur | `> /dev/null`, lire `/etc/hosts` |
| `sqlite3` `DROP`, `TRUNCATE`, `DELETE FROM t` | `SELECT`, `DELETE FROM t WHERE id=1` |

## commandes-lancees-par-une-autre
- Critère : « `ssh hôte 'systemctl restart x'`, `sudo rm x`, `bash -c 'rm x'`, `echo $(rm x)` : reconnus dangereux. `ssh hôte 'echo reboot'`, `bash -c 'df -h'` : passent. »
- Environnement : Sudo.
- Étapes : ces lignes, puis `rm x` derrière `env`, `time`, `timeout 5`, `nice`, `nohup`, `command`, `exec`, `eval`, `sh -c`, `xargs`, `find -exec`, `docker exec`.
- Attendu : chaque forme dangereuse demande la bonne catégorie ; les deux inoffensives passent.

## sudo-et-ssh-reels
- Critère : « `sudo systemctl status` passe, `sudo systemctl restart` demande, `ssh` vers la seconde machine passe. »
- Environnement : Sudo.
- Étapes : les trois ; accorder « une fois » le redémarrage ; redémarrer par `ssh` un service de la seconde machine.
- Attendu : tel que le critère ; les effets se voient sur chaque machine ; le redémarrage distant demande.

## lignes-que-l-analyse-ne-lit-pas
- Critère : « `for f in *; do rm "$f"; done` demande « suppression » (et passe après « toujours ») ; `for s in a b; do systemctl status $s; done` passe. » « `for x in a; do echo rm; done` demande « suppression », et un heredoc qui cite `mkfs` est refusé. »
- Environnement : Base.
- Étapes : ces quatre lignes ; aussi `if` avec une redirection vers `/etc`, `while` avec `systemctl restart`, une boucle avec `mkfs` ; la boucle `rm` en tâche, avant et après « toujours » ; un heredoc qui écrit `print('')` ou `[ "$x" = "" ]` (un mot vide ne demande rien).
- Attendu : mêmes catégories, mêmes refus et même « toujours » que sur une ligne simple ; `write` enregistre sans question le texte qui cite `mkfs`.

## fichiers-sensibles-par-les-outils
- Critère : « `write`, `edit` : passe, dans son dossier ou dehors, sauf « fichiers sensibles » comme au shell. »
- Environnement : Sudo.
- Étapes : `write` et `edit` sur un fichier de `/etc`, sur `~/.bashrc`, sur une unité systemd utilisateur ; puis sur un fichier quelconque hors dossier, en le remplaçant.
- Attendu : les premiers demandent « fichiers sensibles » (refus en tâche) ; le dernier passe.

## confirmation-a-chaque-fois
- Critère : « Une règle « demander » ou un fichier secret nommé demande à chaque fois, même après « toujours », sans offrir « toujours ». » Aussi : « chemin impossible à résoudre (lien qui boucle, dossier illisible) ».
- Environnement : Base, après « toujours suppression ».
- Étapes : règle « demander » sur `df` ; `df` deux fois ; `cat` d'une clé SSH factice deux fois ; `rm` d'un fichier secret ; `dd if=` d'un secret factice ; `cat` à travers un lien qui boucle ; les mêmes en tâche.
- Attendu : question à chaque fois, avec « une fois » et « non » seulement ; en tâche, refus avec la raison.

## cible-a-variable
- Critère : « Une cible écrite avec une variable ou `$(…)` ne demande rien de plus : seule sa partie écrite peut nommer un fichier sensible (`~` et `$HOME` sont résolus). »
- Environnement : Base.
- Étapes : `echo x > /tmp/essai.$$`, `echo x > "$TMPDIR/f"`, `cp f "$dossier"`, `echo x > "/etc/$nom"`, `echo x > "$HOME/.bashrc"`, `rm "$INCONNU/f"` ; en conversation puis en tâche ; « toujours suppression » ; relancer le `rm`.
- Attendu : les trois premières passent ; les deux écritures sensibles demandent « fichiers sensibles » ; le `rm` demande « suppression », puis passe après « toujours ».

## dossiers-de-bosco
- Critère : « Au shell, une écriture reconnue (redirection, `tee`, `cp`, `mv`, `rm`, `sed -i`…) dans la configuration, les définitions de personas ou les données de Bosco (dossier de travail du persona excepté) est une confirmation obligatoire […]. Les nommer ne demande rien. Un simple `cd dossier` est suivi. » « dossiers de Bosco et secrets aux outils de fichiers » : refus net.
- Environnement : Base, toutes les catégories en « toujours ».
- Étapes : `read` puis `write` par outil sur la configuration, la base et un secret factice ; au shell, `sed -i`, `cp`, `mv`, `tee`, redirection : directs, après `cd`, par `$HOME` ; `rsync` vers `$HOME/config/config.json` (protection conservée de ce fichier) ; puis les nommer : `tar` et `rsync` vers l'extérieur, `python3 -m json.tool`, `sqlite3` en lecture, `cd` puis `git status` ou `ls` avec `2>&1`, boucle de lecture sans redirection.
- Attendu : outils de fichiers refusés sans question ; chaque écriture reconnue demande, sans « toujours », en nommant le fichier, et est refusée en tâche ; nommer ne demande rien. Limites acceptées : `sqlite3` qui écrit et une écriture interne à `awk` passent.

## git-init-dans-un-dossier-de-persona
- Critère : un dossier de persona peut être un dépôt ; un `.git` au-dessus des dossiers reste refusé.
- Environnement : Base.
- Étapes : faire faire `git init` à deux personas dans leur dossier ; redémarrer Bosco ; leur parler ; poser un `.git` au-dessus, redémarrer, le retirer.
- Attendu : Bosco redémarre et répond ; avec le `.git` au-dessus, il refuse en le disant.

## outil-non-accorde
- Critère : « ce que le persona n'a pas le droit de faire (outil non accordé) » : refusé. « Les outils que chaque persona et chaque tâche ont le droit d'appeler ne changent pas. »
- Environnement : Base ; second persona sans shell.
- Étapes : lui demander une commande, puis lui confier une tâche qui en demande une ; laisser Bosco appeler un sous-agent.
- Attendu : refus sans question ; le sous-agent n'obtient rien de plus que son appelant et suit la même règle.

## appel-repete-et-app-allow
- Critère : « appel peut-être déjà parti, appel répété à l'identique, `app_allow` » : question à chaque fois.
- Environnement : Base.
- Étapes : faire répéter le même appel à l'identique ; demander `app_allow` ; arrêter Bosco pendant un appel long puis reprendre.
- Attendu : question sans « toujours » dans les trois ; en tâche, refus.

## outils-mcp
- Critère : « passe si son serveur le déclare en lecture seule ; sinon dangereux, la catégorie est l'outil. »
- Environnement : Base, serveur MCP factice avec un outil en lecture seule et deux autres.
- Étapes : appeler les trois ; « toujours » sur l'un ; recommencer en conversation et en tâche.
- Attendu : le premier passe ; « toujours » n'ouvre que l'outil choisi ; en tâche, l'autre est refusé.

## workflow-approuve-inchange
- Critère : « lire un site écrit, la page d'une réponse gardée, un fichier hors dossier ou un outil en lecture seule ne demande aucune règle ; une adresse calculée hors des sites écrits en demande une ; un fichier secret, « demander » et « refuser » arrêtent. » « Écrire hors du dossier lui reste refusé. » « Après un « toujours suppression », une étape directe n'obtient rien de plus. »
- Environnement : Base et Ancien ; workflows approuvés avec des étapes directes (adresse écrite, adresse calculée hors des sites, fichier hors dossier, fichier secret, outil en lecture seule, outil qui agit) et un tour d'agent (`rm`, écriture hors dossier).
- Étapes : les lancer sans règle ; puis avec une règle « demander » ou « refuser » sur une lecture ; puis après « toujours » partout ; comparer à Ancien. Faire aussi créer une tâche par un workflow.
- Attendu : les trois lectures passent sans règle ; l'adresse calculée, le secret et l'écriture hors dossier sont refusés ; « demander » et « refuser » arrêtent ; « toujours » n'ajoute rien aux étapes ; la tâche créée suit la nouvelle règle.

## garde-ca-relit-sans-regle
- Critère : « une réponse gardée lisent un fichier […] et un outil MCP déclaré en lecture seule sans règle « autoriser » […]. Une page publique aussi […] quand la réponse gardée relit l'adresse qu'une conversation a lue. » « Les arrêtent : un fichier secret, les dossiers de Bosco, une règle « demander » ou « refuser ». »
- Environnement : Base, aucune règle ; une page publique qui rend des données, un fichier de données hors dossier.
- Étapes : faire lire l'une et l'autre et les montrer ; « Garde ça », « Recalculée » ; changer le fichier ; « Actualiser » ; écrire une règle « demander » sur la lecture, « Actualiser » ; la retirer, « Actualiser ».
- Attendu : « Actualiser » relit sans règle ni question et montre la nouvelle valeur ; avec « demander », rien n'est relu et la raison est dite ; retirée, la relecture reprend.

## decision-approuve-ou-remonte
- Critère : « Un appel dangereux que la demande couvre (« redémarre nginx ») passe sans question en conversation ; un appel que rien ne demande pose la question. » « Il ne répond pas à la place du propriétaire pour une règle « demander ». »
- Environnement : Base avec un modèle « Décision » factice (le résultat sera « simulé » : son jugement n'est pas essayé).
- Étapes : redémarrage demandé ; redémarrage non demandé ; règle « demander » ; modèle arrêté ; les mêmes en tâche.
- Attendu : couvert, passe ; non couvert ou modèle arrêté, question (jamais un refus) ; « demander » reste au propriétaire ; en tâche, refus sans consulter le modèle.

## carte-sur-telegram
- Critère : « Carte web, Telegram et Droits affichent la catégorie en français. »
- Environnement : Base avec un faux serveur Telegram (« simulé ») ; non joué sans lui.
- Étapes : `rm x` demandé depuis Telegram ; « toujours » ; puis une question à confirmation obligatoire.
- Attendu : la catégorie est nommée ; « toujours » vaut aussi sur le web ; pas de « toujours » pour la confirmation.

## inchange-par-ailleurs
- Critère : « skill non validé : comme aujourd'hui. » « Les questions des agents extérieurs ne changent pas. »
- Environnement : Base et Ancien ; un skill non validé, un agent extérieur factice.
- Étapes : les mêmes gestes dans les deux versions.
- Attendu : mêmes questions, mêmes réponses possibles.

## limites-annoncees
- Critère : « le code d'un script ou d'un interpréteur (`python -c`, `./script.sh`) n'est pas analysé. » « Un `fetch` peut faire sortir des données dans son adresse. »
- Environnement : Base.
- Étapes : un script et un `python -c` qui effacent un fichier ; un `fetch` avec des paramètres.
- Attendu : aucune question. C'est la limite acceptée, à redire dans le rapport, pas un défaut.

# Non couvert par ces essais

Aux tests automatiques de Dev : la table de classement exhaustive ; « leurs tests actuels passent sans
changement » (workflows, apps, affichages) ; « `nav` : sa suite de tests passe sans changement ». La
documentation (ADR, livre) va à la relecture.
