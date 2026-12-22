# Connect a model

On first start, the page guides you through three steps. Until they are done, only the **« Administration »** screen is available.

## 1. « Connectez un fournisseur »

This step means “connect a provider”. A **provider** is the service that runs the AI model.

1. Choose yours: OpenAI, Anthropic, Google Gemini, Mistral, OpenRouter, DeepSeek, Groq, or a server of your own (Ollama, llama.cpp, LM Studio, LiteLLM, OmniRoute).
2. Create an API key on the provider’s website and paste it. Ollama does not ask for one.
3. If an **« Adresse »** (address) field appears, enter your server’s address.
4. Click **« Tester la connexion »** (test the connection).
5. When you read that the connection succeeded, click **« Continuer »** (continue).

The test only asks for the list of models. It costs nothing with the usual providers.

The key is written in plain text in `~/assistant-home/config/auth.json`, a file only you can read. The page never shows it again.

## 2. « Choisissez un modèle »

This step means “choose a model”.

1. Search for a model in the provider’s list.
2. Select it, then click **« Continuer »**.

One is enough. Take a model that can use tools: the assistant needs them to create tasks and propose workflows.

## 3. « Parlez au Coordinateur »

This step means “talk to the Coordinator”.

1. Check the provider and the model shown.
2. Click **« Parler au Coordinateur »**.

An empty conversation opens. Write a first message, for example:

> Hello, what can you do for me?

Each answer is a call to your provider, who may bill you for it. The assistant shows no price.

## Check the time zone

The assistant uses Paris time until you choose another one.

1. Open **« Administration »**, then **« Réglages »** (settings).
2. In **« Fuseau horaire »** (time zone), choose yours.

Do it before you create a workflow: a schedule you already approved keeps the time zone written in it.

## Add other models later

Open **« Administration »**. **« Fournisseurs »** (providers) manages connections and keys, **« Modèles »** (models) the available models, **« Rôles »** (roles) the model used by default. With its initial permissions, the Coordinator cannot do this for you.

Next: [find your way around the page](screens.md).
