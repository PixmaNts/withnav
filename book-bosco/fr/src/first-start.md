# Ouvrir la page et connecter un modèle

À la fin de cette page, Bosco vous répond.

## 1. Ouvrir la page

Un navigateur doit être **appairé**, c’est-à-dire reconnu par Bosco. Bosco donne pour cela un lien qui ne sert qu’une fois.

1. Sur la machine de Bosco, demandez un lien :

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

2. Copiez l’adresse affichée après `open`. Elle ressemble à `http://127.0.0.1:8711/#pair=…`.
3. Ouvrez-la dans votre navigateur, dans les cinq minutes.

Le navigateur reste connecté 30 jours. Si vous lisez « Appairage refusé », le lien a expiré ou a déjà servi : redemandez-en un.

**Bosco est sur un serveur ?** L’adresse `127.0.0.1` ne marche que sur la machine elle-même. Depuis votre ordinateur, ouvrez un tunnel SSH, laissez-le ouvert, puis ouvrez le lien :

```sh
ssh -L 8711:127.0.0.1:8711 vous@votre-serveur
```

Pour un téléphone, un mot de passe ou une adresse en `https`, voyez [Accès](sign-in.md).

## 2. Connecter un modèle

La page vous guide en trois étapes. Tant qu’elles ne sont pas finies, seule l’« Administration » reste accessible.

### « Connectez un fournisseur »

Un **fournisseur** est le service qui fait tourner le modèle d’IA.

1. Choisissez le vôtre : OpenAI, Anthropic, Google Gemini, Mistral, OpenRouter, DeepSeek, Groq, ou un serveur à vous (Ollama, llama.cpp, LM Studio, LiteLLM, OmniRoute).
2. Créez une clé d’API sur le site du fournisseur et collez-la. Ollama, llama.cpp et LM Studio n’en demandent pas.
3. Si un champ « Adresse » s’affiche, saisissez l’adresse de votre serveur.
4. Cliquez sur « Tester la connexion », puis sur « Continuer ».

Le test demande seulement la liste des modèles. Il ne coûte rien chez les fournisseurs habituels.

La clé est écrite en clair dans `~/bosco-home/config/auth.json`, un fichier que vous seul pouvez lire. La page ne la réaffiche jamais.

### « Choisissez un modèle »

1. Cherchez un modèle et sélectionnez-le. Prenez-en un qui sait utiliser des outils : Bosco en a besoin.
2. Si le champ « Taille du contexte » s’affiche, remplissez-le, par exemple `128000`.
3. Cliquez sur « Continuer ».

La **taille du contexte** est tout ce que le modèle peut lire en une fois, comptée en jetons. Pour un service en ligne, elle est sur la page du modèle. Pour un serveur à vous, c’est celle avec laquelle vous l’avez lancé (`OLLAMA_CONTEXT_LENGTH` pour Ollama, `--ctx-size` pour llama.cpp).

Dans le doute, mettez une taille plus petite, mais pas sous `16000`. Sous `8192`, Bosco ne peut pas répondre. Vous la corrigerez dans « Administration », « Modèles », champ « Contexte ».

### « Parlez à Bosco »

Cliquez sur « Parler à Bosco », puis écrivez :

> Bonjour, que sais-tu faire pour moi ?

Chaque réponse est un appel à votre fournisseur, qui peut vous le facturer. Bosco n’affiche pas de prix.

## 3. Choisir votre fuseau horaire

Bosco utilise l’heure de Paris tant que vous n’en choisissez pas une autre. Ouvrez « Administration », « Réglages », puis « Fuseau horaire ».

Faites-le avant de créer un workflow : un horaire déjà accepté garde le fuseau écrit dedans.

## 4. Se repérer

La page a six **vues**, dans la barre de navigation.

| Vue | Vous y allez pour |
|---|---|
| « Aujourd’hui » | Voir ce qui vous attend : propositions, questions, vos tâches, vos rappels. |
| « Travail » | Suivre les tâches, les tâches programmées et les rappels. |
| « Workflows » | Lire un workflow et ses exécutions, le mettre en pause. |
| « Conversation » | Parler à un persona. |
| « Personas » | Régler le rôle, le modèle et les droits de chacun. |
| « Administration » | Modèles, secrets, appareils, sauvegardes, Telegram. |

**Commencez par « Aujourd’hui ».** Le nombre à côté de son nom compte ce qui attend un geste de vous.

- Vos apps ont leur propre barre, à part des vues : voir [Apps](apps.md).
- La page se relit toutes les 30 secondes. « Actualiser » le fait tout de suite.
- Sur un écran large, « Chat à côté » garde une conversation visible à côté des autres vues.
- Le bouton « Thème » règle les couleurs, le mode clair ou sombre et la place des barres. Ces choix restent dans ce navigateur.
- Sur un téléphone, les vues sont des onglets en bas. « Conversation » s’y appelle « Chat », « Administration » s’y appelle « Admin ».

## Ajouter d’autres modèles

« Administration » a trois entrées pour cela : « Fournisseurs » pour les connexions et les clés, « Modèles » pour les modèles disponibles, « Rôles » pour celui qui sert par défaut.

Suite : [première conversation, premier workflow](first-workflow.md).
