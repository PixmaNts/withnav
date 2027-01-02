# Agents extérieurs et serveurs MCP

Deux façons d’étendre ce que Bosco sait faire.

| | C’est | Exemple |
|---|---|---|
| **Serveur MCP** | Un programme qui apporte des outils à vos personas | une recherche web, vos mails |
| **Agent extérieur** | Un autre programme qui mène un travail avec son propre modèle et ses propres outils | nav, Claude Code, Codex |

N’ajoutez que ceux auxquels vous faites confiance : ils s’exécutent avec votre compte.

## Ajouter un serveur MCP

1. Ouvrez « Administration », puis « Serveurs MCP ».
2. Cliquez sur « Ajouter un serveur HTTP » ou « Ajouter une commande locale ».
3. Remplissez le formulaire, puis « Enregistrer ». Le champ « Jeton » range le jeton dans le coffre à votre place.
4. Dans « Personas », cochez ses outils pour un persona et enregistrez.

Il n’y a rien à redémarrer. Si Bosco ne joint pas la nouvelle adresse d’un serveur, il le dit et garde l’ancienne connexion.

**Ou demandez à Bosco** : `ajoute camofox, à l’adresse https://camofox.example/mcp`. Il le propose.

1. Saisissez le jeton dans le champ de la proposition, puis « Enregistrer dans le coffre ».
2. Cliquez sur « Tester », cochez les outils à accorder.
3. Cliquez sur « Enregistrer ». Si vous écartez la proposition, le jeton est effacé.

- Bosco ne propose que des serveurs HTTP. Les connexions OAuth ne sont pas prises en charge.
- Remplacer un serveur retire les droits donnés sur l’ancien, sauf les outils cochés.
- Ne collez jamais un jeton dans la conversation. Si c’est fait, renouvelez-le chez le service.

## Confier un travail à un agent extérieur

Écrivez par exemple « demande à Claude Code de corriger les tests qui échouent, et dis-moi ce qu’il a changé ».

### Déclarer un agent

L’agent doit déjà marcher, avec son modèle et son compte, sur la machine où il tourne. Bosco le lance avec le compte qui fait tourner Bosco.

1. Ouvrez « Administration », puis « Agents extérieurs ».
2. Cliquez sur « Ajouter un agent ».
3. Remplissez « Identifiant », « Nom », le programme, les arguments (un par ligne) et le dossier où il travaillera.
4. Cliquez sur « Essayer ». Bosco lance le programme, lit son nom, sa version et ses modes, puis l’arrête.
5. Cliquez sur « Enregistrer ».

| Agent | Programme | Arguments |
|---|---|---|
| nav | `nav` | `acp` |
| Claude Code | `claude-agent-acp` | aucun |
| Codex | `codex-acp` | aucun |

`claude-agent-acp` et `codex-acp` sont des programmes à part, distribués par npm sous les noms `@agentclientprotocol/claude-agent-acp` et `@agentclientprotocol/codex-acp`. Ils ont besoin de `node`. Si Bosco ne trouve pas un programme par son nom, donnez son chemin complet.

**Sur une autre machine, par SSH.** Le programme est `ssh`. Les arguments sont, un par ligne, la machine (`vous@machine`), `nav`, puis `acp`. Le dossier est alors celui de l’autre machine, et Bosco ne le vérifie pas avant de lancer. `ssh` ne peut rien vous demander : la machine doit déjà être connue et la clé utilisable sans saisie ([sur NixOS](nixos.md#lui-ouvrir-une-autre-machine)). Pour une clé tenue par un agent SSH, ajoutez dans « Variables (une par ligne) » :

```text
SSH_AUTH_SOCK={env:SSH_AUTH_SOCK}
```

**Les secrets.** Une variable s’écrit `NOM={secret:nom}` (un secret de Bosco) ou `NOM={env:NOM_CHEZ_BOSCO}`. N’écrivez jamais un jeton dans les arguments.

**Ou demandez à Bosco** : « prépare un agent Codex dans /home/moi/projet ». Il le propose. Vérifiez la commande (« Corriger » ouvre le formulaire, où « Essayer » la lance), puis cliquez sur « Enregistrer » ou « Écarter ». Rien n’est lancé avant.

### Choisir le mode

Le champ « Mode » est réglé sur « Bypass : il agit sans demander ». L’agent écrit des fichiers et lance des commandes sans vous consulter. Bosco active pour cela le mode correspondant de l’agent : `bypass` pour nav, `bypassPermissions` pour Claude Code, `agent-full-access` pour Codex.

Pour changer, cliquez sur « Modifier », choisissez, puis « Enregistrer » :

- « Son propre mode » : l’agent garde ses réglages à lui. Il ne demande votre accord que si ces réglages le prévoient.
- un des modes qu’il a annoncés pendant l’essai, sous son nom d’origine.

Un agent qui ne propose pas le bypass garde son propre mode, et « Agents extérieurs » le dit. La tâche indique le mode réellement utilisé.

### Autoriser Bosco

Déclarer un agent ne suffit pas.

1. Ouvrez « Personas », puis Bosco.
2. Dans « Droits (outils) », sous « Agents extérieurs », cochez l’agent.
3. Cliquez sur « Enregistrer ».

Bosco le voit dans les conversations ouvertes ensuite, pas dans celles déjà ouvertes. Lui seul peut avoir ce droit. Si « N’utiliser que ce modèle » est coché pour lui, rien n’est confié : l’agent appelle son propre modèle.

### Confier un travail et le suivre

Demandez-le dans une conversation avec Bosco. **Le travail part sans vous demander**, sauf si une de vos règles « demander » le vise, y compris vers un agent en mode « Bypass ». L’agent reçoit le but écrit par Bosco et vos mots de ce message, rien d’autre de Bosco.

Le travail est une tâche dans « Travail » et continue en arrière-plan. La tâche montre ensuite la réponse de l’agent, les outils qu’il a utilisés, son mode et sa version. Cette réponse est un texte venu de l’extérieur : relisez avant de vous y fier.

- Un seul travail à la fois par agent. Pendant ce temps, une autre demande est refusée.
- 30 minutes de travail au plus. L’attente de votre accord ne compte pas.
- Pour arrêter : ouvrez la tâche, cliquez sur « Arrêter », puis sur « Arrêter la tâche ». Ce qui est déjà fait reste fait.

Bosco **ne relance jamais** ce travail : l’agent a peut-être déjà modifié des fichiers ou envoyé quelque chose. Si Bosco redémarre, ou perd le lien avec l’agent pendant le travail, la tâche devient « Échouée » avec « Résultat inconnu ». Vérifiez ce qui a été fait, puis redemandez-le dans la conversation. La mention « L’agent n’a rien reçu » signifie que rien n’a commencé.

### Répondre à une demande de l’agent

Quand l’agent demande un accord, la tâche affiche « Attend votre accord » et « Aujourd’hui » la signale. La demande montre l’appel, par exemple la commande et les dossiers touchés. « Autoriser une fois » ou « Refuser » ; il n’y a pas de « toujours ». [Délais et Telegram](answering.md#si-vous-ne-répondez-pas).

Si l’agent change l’appel pendant que vous le lisez, rien n’est accordé.

### Ce qu’il faut savoir

- L’agent suit ses propres règles. Bosco relaie ses demandes, mais **ne l’enferme pas** : le dossier choisi ne limite pas ce qu’il peut lire ou modifier. Les règles et les droits de vos personas ne s’appliquent pas à lui.
- Il appelle son propre modèle, avec son propre compte, qui peut vous être facturé.
- Par SSH, un arrêt peut ne pas arrêter le travail sur l’autre machine. La tâche le dit quand l’agent n’a pas confirmé.
- Retirer le droit ou mettre l’agent « En pause » ne coupe pas un travail en cours.

### Quand ça ne marche pas

L’agent, dans « Agents extérieurs », montre le résultat du dernier essai, souvent suivi du message du programme.

| Vous lisez | Que faire |
|---|---|
| « Commande introuvable sur la machine qui héberge Bosco. » | Donnez le chemin complet du programme. |
| « La commande s’est arrêtée ou n’a pas répondu en ACP. » | Lisez le message en dessous. S’il nomme `node`, ce programme manque à Bosco. |
| « Pas de réponse dans le délai. » | Lancez la commande vous-même, avec le compte de Bosco, et voyez ce qui l’attend. |
| « Demande une connexion à son compte, sur sa machine » | Connectez l’agent à son compte, avec l’utilisateur et la machine qui le font tourner. |
| « Ce dossier n’existe pas sur la machine qui héberge Bosco. » | Créez-le, ou corrigez le chemin. |
| `Could not resolve hostname` | Le nom de la machine est faux ou inconnu du réseau. |
| `has no usable model` (nav) | Réglez d’abord un modèle dans nav, sur la machine où il tourne. |
| `Permission denied (publickey` (SSH) | La clé n’est pas acceptée, ou elle est tenue par un agent SSH : voyez la variable ci-dessus. |

Suite : [sauvegarder, restaurer, mettre à jour](backup-update.md).
