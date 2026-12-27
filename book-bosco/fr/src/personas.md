# Régler les personas et leurs droits

Ouvrez « Personas » et choisissez celui à régler. Après une modification, cliquez sur « Enregistrer ». Ce que vous enregistrez vaut aussitôt, y compris dans les conversations déjà ouvertes, à partir de votre prochain message. Une réponse en cours se termine avec ce qu’elle avait ; un droit retiré est refusé tout de suite. La conversation dit en une ligne quels outils ont changé.

## Changer le rôle ou le modèle

- « Rôle » dit au persona qui il est et ce qu’il doit faire. Écrivez-le à la deuxième personne. Ceux d’origine sont en français, et vous pouvez les réécrire. Dans une installation faite avant la version 0.14, ils restent en anglais : Bosco ne réécrit jamais une définition déjà enregistrée.
- « Modèle de ce persona » remplace le modèle par défaut.

**Choisir qui lit.** Sous le modèle, « Qui lit ce que lit ce persona » liste chaque modèle, avec ce qu’il reçoit et quand, selon les réglages enregistrés. Cochez « N’utiliser que ce modèle » pour que rien d’autre ne lise ses conversations : les résumés, l’apprentissage, la relecture et la vérification de l’objectif passent par son modèle ; le jugement des permissions, le tri avant résumé et la surveillance des longs travaux ne sont plus faits, et un appel sans règle écrite vous est demandé. Aucun autre modèle ne prend sa place, même en panne. Un workflow qui confierait ses données à un autre modèle est refusé, à la proposition comme à l’exécution. Il ne peut ni déléguer ni confier une tâche à un persona qui lit avec un autre modèle, ou qui n’a pas lui-même « N’utiliser que ce modèle » ; vous le pouvez depuis la page. Le Coordinateur, avec son propre modèle, peut encore lire les tâches que ce persona écrit et ses réponses à une délégation. Choisir un autre modèle dans une conversation reste possible après confirmation ; après un redémarrage de Bosco, confirmez à nouveau.

## Donner un droit

Dans « Droits (outils) », une case cochée permet au persona d’utiliser un outil. Il peut encore vous demander votre accord à chaque fois.

| Vous voulez | Groupe | Outil |
|---|---|---|
| Lire une page web | « Web » | `fetch` |
| Dessiner ses réponses | « Réponses dessinées » | le groupe entier |
| Exécuter des commandes | « Shell » | `bash` |
| Poser des rappels pour vous | « Rappels » | `timer_create` |
| Changer les réglages de Bosco | « Réglages de Bosco » | le groupe entier, Coordinateur seulement |
| Vous préparer des missions | « Missions » | `mission_draft`, Coordinateur seulement |
| Vous préparer un persona | « Introspection » | `persona_draft`, Coordinateur seulement |
| Confier un travail à un autre persona | « Délégation » | `persona_delegate`, Coordinateur seulement |

**Changer les réglages en le demandant.** Écrivez par exemple « garde une semaine de détail des exécutions ». Le Coordinateur prépare le changement, et une feuille montre dans la conversation chaque réglage avant et après. Rien ne change tant que vous n’appuyez pas sur « Enregistrer ». Depuis Telegram, ouvrez cette conversation sur la page de Bosco pour appuyer. Il ne peut pas changer l’adresse publique, Telegram, les serveurs MCP, les fournisseurs, les modèles, la connexion, les secrets ni les droits. Dans une installation faite avant la version 0.14, donnez-lui d’abord ce droit : dans « Personas », ouvrez « Coordinator », dépliez « Droits (outils) », cochez « Réglages de Bosco » et enregistrez.

**Attention à `bash`.** Il exécute des commandes avec votre compte utilisateur. Le dossier du persona ne l’enferme pas.

**Sans vous.** Un persona qui a `bash` ou `fetch` les utilise aussi quand personne n’est là : un travail confié par le Coordinateur, une tâche automatique, une tâche que vous lancez. Chaque appel est jugé : vos règles, puis s’il ne fait que lire, s’il se défait, s’il touche un secret, s’il agit à l’extérieur et s’il sert l’objectif. Un appel refusé ne part pas ; le persona en lit la raison et essaie autrement, ou la tâche devient « Bloquée » avec la raison. La tâche montre ce qui a été lancé et ce qui l’a autorisé. Il faut un modèle pour « Décision » (**Administration > Rôles**) ; sans lui, seules vos règles écrites laissent passer un appel. Ce qui compte comme votre demande : vos mots du tour qui confie le travail (pas la reformulation du Coordinateur), et une tâche que vous avez écrite ou que vous lancez vous-même. Une tâche créée par un persona et démarrée toute seule n’en donne aucune : seul ce qui lit, se défait ou ne change rien est lancé. Une mission programmée ne fait ni l’un ni l’autre.

**Agir sur une autre machine.** Avec « Shell », un persona travaille aussi par `ssh` sur les machines que le compte de Bosco sait déjà joindre, sans rien y installer. Écrivez par exemple « regarde l’espace disque de `mon-serveur` ». Il ne crée ni ne lit aucune clé : c’est vous qui ouvrez l’accès, machine par machine ([sur NixOS](nixos.md#lui-ouvrir-une-autre-machine)).

« Accès » sur « Lecture seule » retire au persona ses outils d’écriture et `bash`, mais ne change rien aux outils des serveurs MCP.

## Après une mise à jour

Quand une version apporte de nouveaux droits à un persona fourni avec Bosco, « Aujourd’hui » et « Personas » les disent en mots : « Bosco peut maintenant : … Donner ces droits au Coordinateur ? ». « Donner ces droits » les accorde aussitôt ; « Choisir » les précoche dans le persona, sans rien enregistrer ; « Non merci » les écarte. Un droit que vous avez retiré vous-même n’est pas reproposé. Sur une installation plus ancienne, Bosco ne peut pas toujours le savoir : il le signale par « Certains ont peut-être été retirés par vous ».

Le rôle n’est jamais changé tout seul. Si le vôtre est l’ancien, vous pouvez prendre le nouveau après comparaison. Si vous l’avez modifié, Bosco signale seulement qu’une nouvelle version existe.

## Créer, suspendre, supprimer

- « Créer un persona » : il faut au moins un identifiant et un rôle. Il est disponible aussitôt.
- « Mettre en pause » : le persona ne commence plus rien et refuse vos messages.
- « Supprimer ce persona » : efface pour de bon ses conversations et son dossier. La page montre la liste avant de confirmer. Le Coordinateur ne peut pas être supprimé.

## Retirer un droit donné

1. Ouvrez « Administration », puis « Droits ».
2. Trouvez la ligne et cliquez sur « Retirer ».
3. Lisez ce qui cessera de marcher, puis cliquez sur « Confirmer le retrait ».

Cet écran liste ce que vous avez accordé en plus des cases cochées : les règles enregistrées avec un bouton `Always`, les droits des workflows, et les [boutons d’extension qui envoient sans demander](extensions.md#les-boutons-qui-agissent-à-lextérieur).

## Enregistrer un secret

Ne collez jamais un mot de passe dans une conversation.

1. Ouvrez « Administration », puis « Secrets ».
2. Remplissez « Nom du secret » et « Valeur ».
3. Cliquez sur « Enregistrer le secret ».

La valeur n’est plus jamais affichée. Vous l’utilisez ensuite par son nom, sous la forme `{secret:nom}`, par exemple dans un serveur MCP. Les clés des modèles se règlent à part, dans « Fournisseurs ».

**Quand un persona demande un secret.** La conversation affiche « Secret demandé », avec la raison et le nom sous lequel il sera rangé. Saisissez la valeur puis cliquez sur « Enregistrer dans le coffre », ou sur « Ignorer ». Le persona n’apprend que le nom. La demande ne se règle que sur la page de Bosco : Telegram dit seulement qu’elle y attend, avec le lien vers la conversation si l’adresse de la page est réglée, et un message n’est jamais pris pour le secret. Le Coordinateur en a le droit d’origine ; pour un autre persona, cochez `request_secret` dans ses droits.

## Ajouter des outils avec un serveur MCP

Un **serveur MCP** est un programme qui apporte des outils, comme une recherche web ou une messagerie. Il s’exécute avec votre compte : n’ajoutez que ceux auxquels vous faites confiance.

1. Ouvrez « Administration », puis « Serveurs MCP ».
2. Cliquez sur « Ajouter un serveur HTTP » ou « Ajouter une commande locale ».
3. Remplissez le formulaire, puis cliquez sur « Enregistrer ».
4. Dans « Personas », cochez ses outils pour un persona et enregistrez.

**Le demander au Coordinateur.** Écrivez par exemple « ajoute camofox, à l’adresse https://camofox.example/mcp ». Le Coordinateur le propose dans la conversation et dans « Aujourd’hui » : l’adresse, les outils demandés et qui les aura. Saisissez le jeton dans le champ « Jeton », puis cliquez sur « Enregistrer dans le coffre » : il n’entre ni dans la conversation ni chez le modèle. Cliquez sur « Tester », cochez les outils à accorder, puis sur « Enregistrer ». Remplacer un serveur retire les droits que les personas avaient sur l’ancien, sauf les outils cochés. Si vous écartez la proposition, le jeton est effacé. Depuis Telegram, ouvrez la page de Bosco. Il ne propose que des serveurs HTTP, et les connexions OAuth ne sont pas prises en charge. Ne collez jamais un jeton dans la conversation ; si c’est fait, renouvelez-le chez le service. Dans une installation plus ancienne, cochez d’abord « Serveurs MCP » dans les droits du persona « Coordinator ».

Dans le formulaire d’Administration, le champ « Jeton » range aussi le jeton dans les secrets à votre place.

Il n’y a rien à redémarrer : le persona a les outils à son prochain message. Si Bosco ne joint pas la nouvelle adresse d’un serveur, il le dit et garde l’ancienne connexion.

Le Coordinateur peut aussi confier un travail à nav, Claude Code ou Codex : voyez [Agents extérieurs](outside-agents.md).

Suite : [les agents extérieurs](outside-agents.md).
