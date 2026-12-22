# Limites connues

Ce qui peut surprendre dans la version 0.11.0, et quoi faire à la place.

## Workflows

**Une carte expire au bout d’une heure.** Sans réponse, elle compte comme un refus. Pour une carte créée pendant les heures calmes, l’heure se compte à partir de leur fin, sauf si le workflow a marqué sa question comme urgente. Un workflow prévu à une date précise doit être approuvé avant cette date.\
→ Demandez un workflow quand vous êtes disponible pour l’approuver. Pour une question posée par un workflow, faites prévoir une suite sans danger en cas de refus.

**Un serveur injoignable arrête l’exécution.** Un workflow ne sait pas continuer après l’échec d’une étape. Trois échecs de suite le mettent hors service.\
→ Ne vous en servez pas pour surveiller un service qui peut tomber. Séparez en plusieurs workflows ce qui ne doit pas s’arrêter ensemble. Pour réparer : [après trois échecs](control-workflows.md#réparer-un-workflow-arrêté-après-trois-échecs).

**Un workflow lancé par une source HTTP reprend tard après une question.** Votre réponse est enregistrée, mais l’exécution ne reprend qu’à la prochaine lecture réussie de la source. Si la source est arrêtée ou en panne, elle reste bloquée. L’attente du résultat d’un autre workflow a le même défaut.\
→ Ne mettez pas de question dans ces workflows. Faites-leur créer une tâche pour vous.

**La limite d’exécutions par jour ignore les sources HTTP.** La carte l’affiche, mais elle ne s’applique pas à ces départs.\
→ Espacez plutôt les lectures de la source.

**Une source HTTP en panne ne vous prévient pas.**\
→ Regardez « Sources HTTP », dans « Workflows », de temps en temps.

**Un workflow ne peut pas donner d’échéance à une tâche.**\
→ Faites écrire la date dans la tâche, puis ajoutez l’échéance vous-même avec « Modifier ». Dans une conversation, le Coordinateur peut créer une tâche avec une échéance.

**Un workflow ne lit presque aucune page web.** Chaque adresse doit être autorisée par une règle écrite, et aucun écran ni aucune commande de l’assistant ne permet de l’écrire.\
→ Pour des données publiques en JSON, utilisez une [source HTTP](triggers.md#un-flux-public). Pour le reste, passez par un serveur MCP.

**Un workflow qui utilise un outil MCP échoue sans règle enregistrée.** Personne ne peut répondre à une demande d’autorisation pendant une exécution.\
→ Avant de l’activer, faites utiliser cet outil par le même persona dans une conversation, et acceptez avec le bouton qui commence par `Always`.

**Aucun bouton ne lance un workflow tout de suite.** Seul un workflow [lancé par une note](triggers.md#une-note-de-vous) part à la demande.\
→ Demandez un départ dans quelques minutes, puis faites corriger l’horaire.

**Une étape de décision demande un modèle spécial.** Sans modèle de type « Décision » dans « Rôles », la proposition est refusée.\
→ Demandez au Coordinateur une condition simple, ou une étape confiée au persona.

## Personas

**Les personas ont peu de droits au départ.** Ils ne lisent pas le web et ne lisent pas les PDF. Le Coordinateur ne sait ni ajouter un modèle, ni préparer un persona, ni poser un rappel, même si certains écrans le laissent croire.\
→ [Cochez les droits utiles](personas.md#donner-un-droit). Pour un PDF, joignez son texte.

## Rappels et Telegram

**Un rappel ne s’affiche que dans la page.**\
→ Pour être prévenu sur votre téléphone, demandez au Coordinateur un workflow à la même heure. Il confie une tâche automatique à un persona, qui vous envoie son résultat sur Telegram. Les alertes Telegram et les [tâches automatiques](tasks.md#laisser-un-persona-prendre-ses-tâches) de ce persona doivent être activées.

**Le bot ignore les photos, les fichiers et les messages vocaux, sans le dire.**\
→ Envoyez du texte, ou passez par la page.

**Une partie des messages est en anglais** : [leur sens est ici](telegram.md#les-messages-en-anglais). Les commandes du terminal sont en anglais aussi, comme le bouton `Always`.

## Sauvegardes et accès

**Après une restauration, d’anciens navigateurs sont acceptés à nouveau.** C’est le cas de tous ceux que vous avez déconnectés depuis la sauvegarde.\
→ Lancez `pair --revoke-all` avant de redémarrer, comme dans [la procédure](backup-update.md#restaurer-sur-la-même-machine). Vérifiez aussi « Droits ».

**Les sauvegardes sont sur le même disque que l’assistant.**\
→ Copiez-les ailleurs, et la clé du coffre à part.

**Les commandes `pair` affichées par le programme et par la page oublient `--home`.** Telles quelles, elles répondent `run serve first`.\
→ Utilisez celle de [cette page](devices.md#le-premier-navigateur).

**La source webhook ne marche que sur `127.0.0.1`.** Vous ne pouvez pas l’utiliser en même temps que l’accès direct depuis un téléphone.\
→ Remplacez le webhook par un horaire répété, ou accédez à la page par un tunnel SSH.

Suite : [résoudre un problème](troubleshooting.md).
