# Limites connues

Ce qui peut surprendre dans la version 0.16.0, et quoi faire à la place.

## Workflows

**Une carte expire au bout d’une heure.** Sans réponse, elle compte comme un refus. Pour une carte créée pendant les heures calmes, l’heure se compte à partir de leur fin, sauf si le workflow a marqué sa question comme urgente. Un workflow prévu à une date précise doit être approuvé avant cette date.\
→ Demandez un workflow quand vous êtes disponible pour l’approuver. Pour une question posée par un workflow, faites prévoir une suite sans danger en cas de refus.

**Un service injoignable arrête l’exécution.** Un workflow ne sait pas continuer après l’échec d’une étape. [Une panne](control-workflows.md#quand-un-service-extérieur-est-en-panne) ne le met pas hors service : il réessaie à son prochain départ.\
→ Séparez en plusieurs workflows ce qui ne doit pas s’arrêter ensemble. Un workflow qui en appelle un autre compte un échec si celui-ci tombe sur une panne.

**Un workflow ne peut pas donner d’échéance à une tâche.**\
→ Faites écrire la date dans la tâche, puis ajoutez l’échéance vous-même avec « Modifier ». Dans une conversation, le Coordinateur peut créer une tâche avec une échéance.

**Une étape de workflow à adresse fixe ne lit presque aucune page web.** Chaque adresse doit être autorisée par une règle écrite, et aucun écran ni aucune commande de Bosco ne permet de l’écrire.\
→ Pour une recherche, donnez `fetch` à l’étape du persona : la carte approuvée, il lit n’importe quelle page publique. Pour des données publiques en JSON, utilisez une [source HTTP](triggers.md#un-flux-public).

**Une étape de workflow qui appelle directement un outil MCP échoue sans règle enregistrée.** Personne ne peut répondre à une demande d’autorisation pendant une exécution.\
→ Avant de l’activer, faites utiliser cet outil par le même persona dans une conversation, et acceptez avec le bouton qui commence par `Always`.

**Seul un workflow programmé ou [lancé par une note](triggers.md#une-note-de-vous) part à la demande.** Un workflow programmé a « Lancer maintenant » sur sa page.\
→ Pour un autre, donnez-lui un horaire ou faites-le lancer par une note.

**Une étape de décision demande un modèle spécial.** Sans modèle de type « Décision » dans « Rôles », la proposition est refusée.\
→ Demandez au Coordinateur une condition simple, ou une étape confiée au persona.

## Extensions

**Une extension ne surveille rien au fil de l’eau.** Elle ne part seule qu’aux heures de ses rendez-vous, et aucun workflow ni autre persona ne peut s’en servir.\
→ Pour réagir à un événement, demandez un workflow.

**Une extension ne lit pas elle-même un PDF ni un autre fichier qui n’est pas du texte.**\
→ Accordez au Coordinateur un outil MCP en lecture seule qui le lit, puis demandez une extension qui s’en sert, ou donnez le CSV du même relevé.

## Personas

**Les personas ont peu de droits au départ.** Ils ne lisent pas le web et ne lisent pas les PDF. Le Coordinateur ne sait ni ajouter un modèle, ni préparer un persona, ni poser un rappel, même si certains écrans le laissent croire.\
→ [Cochez les droits utiles](personas.md#donner-un-droit). Pour un PDF, joignez son texte.

**Bosco n’additionne pas à votre place.** Il recopie les chiffres d’une lecture ; un total que le modèle calcule est marqué « Donné par le modèle, non vérifié par Bosco » et disparaît d’une réponse recalculée.\
→ Demandez un outil ou un workflow qui donne déjà les totaux.

**L’heure d’une réponse redemandée ne se change pas.**\
→ Retirez-la, puis gardez de nouveau la réponse depuis sa conversation.

**Une commande ou une lecture web lancée sans vous est jugée par un modèle.** Il peut se tromper, et `bash` n’est pas un bac à sable. Sans modèle pour « Décision », seul ce qu’une règle autorise est lancé.\
→ Pour une limite certaine, écrivez une règle de refus, ou ne donnez pas le droit.

**Bosco n’enferme pas un agent extérieur.** nav, Claude Code ou Codex gardent leurs propres règles et leur propre modèle.\
→ Lisez [ce qu’il faut savoir](outside-agents.md#ce-quil-faut-savoir) avant d’en déclarer un.

## Rappels et Telegram

**Un rappel ne s’affiche que dans la page.**\
→ Pour être prévenu sur votre téléphone, demandez au Coordinateur un workflow à la même heure. Il confie une tâche automatique à un persona, qui vous envoie son résultat sur Telegram. Les alertes Telegram et les [tâches automatiques](tasks.md#laisser-un-persona-prendre-ses-tâches) de ce persona doivent être activées.

**Sur Telegram, le bot ne lit que le texte et les images : ni voix, ni vidéo, ni autre fichier.**\
→ Passez par la page.

**Une partie des messages est en anglais** : [leur sens est ici](telegram.md#les-messages-en-anglais). Les commandes du terminal sont en anglais aussi, comme le bouton `Always`.

## Sauvegardes et accès

**Après une restauration, les droits que vous aviez retirés depuis la sauvegarde sont revenus.**\
→ Vérifiez « Droits », comme dans [la procédure](backup-update.md#restaurer-sur-la-même-machine).

**Les sauvegardes sont sur le même disque que Bosco.**\
→ Copiez-les ailleurs, et la clé du coffre à part.

**La commande `pair` écrite par le programme dans son journal oublie `--home`.** Telle quelle, elle répond `run serve first`.\
→ Utilisez celle de [cette page](devices.md#le-premier-navigateur).

**La source webhook ne marche que sur `127.0.0.1`.** Vous ne pouvez pas l’utiliser en même temps que l’accès direct depuis un téléphone.\
→ Remplacez le webhook par un horaire répété, ou accédez à la page par un tunnel SSH.

Suite : [résoudre un problème](troubleshooting.md).
