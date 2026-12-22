# Connecter un modèle

Au premier lancement, la page vous guide en trois étapes. Tant qu’elles ne sont pas finies, seul l’écran « Administration » reste accessible.

## 1. « Connectez un fournisseur »

Un **fournisseur** est le service qui fait tourner le modèle d’IA.

1. Choisissez le vôtre : OpenAI, Anthropic, Google Gemini, Mistral, OpenRouter, DeepSeek, Groq, ou un serveur à vous (Ollama, llama.cpp, LM Studio, LiteLLM, OmniRoute).
2. Créez une clé d’API sur le site du fournisseur et collez-la. Ollama n’en demande pas.
3. Si un champ « Adresse » s’affiche, saisissez l’adresse de votre serveur.
4. Cliquez sur « Tester la connexion ».
5. Quand vous lisez que la connexion a réussi, cliquez sur « Continuer ».

Le test demande seulement la liste des modèles. Il ne coûte rien chez les fournisseurs habituels.

La clé est écrite en clair dans `~/assistant-home/config/auth.json`, un fichier que vous seul pouvez lire. La page ne la réaffiche jamais.

## 2. « Choisissez un modèle »

1. Cherchez un modèle dans la liste du fournisseur.
2. Sélectionnez-le, puis cliquez sur « Continuer ».

Un seul suffit. Prenez un modèle qui sait utiliser des outils : l’assistant en a besoin pour créer des tâches et proposer des workflows.

## 3. « Parlez au Coordinateur »

1. Vérifiez le fournisseur et le modèle affichés.
2. Cliquez sur « Parler au Coordinateur ».

Une conversation vide s’ouvre. Écrivez un premier message, par exemple :

> Bonjour, que sais-tu faire pour moi ?

Chaque réponse est un appel à votre fournisseur, qui peut vous le facturer. L’assistant n’affiche pas de prix.

## Vérifier le fuseau horaire

L’assistant utilise l’heure de Paris tant que vous n’en choisissez pas une autre.

1. Ouvrez « Administration », puis « Réglages ».
2. Dans « Fuseau horaire », choisissez le vôtre.

Faites-le avant de créer un workflow : un horaire déjà approuvé garde le fuseau écrit dedans.

## Ajouter d’autres modèles plus tard

Ouvrez « Administration ». « Fournisseurs » gère les connexions et les clés, « Modèles » les modèles disponibles, « Rôles » le modèle utilisé par défaut. Le Coordinateur ne peut pas le faire à votre place avec ses droits de départ.

Suite : [se repérer dans la page](screens.md).
