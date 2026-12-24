# Connect a model

On first start, the page guides you through three steps. Until they are done, only the **« Administration »** screen is available.

## 1. « Connectez un fournisseur »

This step means “connect a provider”. A **provider** is the service that runs the AI model.

1. Choose yours: OpenAI, Anthropic, Google Gemini, Mistral, OpenRouter, DeepSeek, Groq, or a server of your own (Ollama, llama.cpp, LM Studio, LiteLLM, OmniRoute).
2. Create an API key on the provider’s website and paste it. Ollama, llama.cpp and LM Studio do not ask for one.
3. If an **« Adresse »** (address) field appears, enter your server’s address.
4. Click **« Tester la connexion »** (test the connection).
5. When you read that the connection succeeded, click **« Continuer »** (continue).

The test only asks for the list of models. It costs nothing with the usual providers.

The key is written in plain text in `~/bosco-home/config/auth.json`, a file only you can read. The page never shows it again.

## 2. « Choisissez un modèle »

This step means “choose a model”.

1. Search for a model in the provider’s list.
2. Select it.
3. If the **« Taille du contexte »** (size of the context) field appears, fill it in, for example `128000`.
4. Click **« Continuer »**.

The **size of the context** is all the model can read at once, counted in tokens. Your provider does not always give it: with OpenAI, Google Gemini, Ollama, LM Studio and sometimes LiteLLM, Bosco asks you for it. When a proxy such as OmniRoute states it, the field is already filled in. If your proxy can send your requests to several models, put the size of the smallest one.

- For an online service, look for it on the model’s page.
- For a server of your own, it is the one you started it with: `OLLAMA_CONTEXT_LENGTH` for Ollama, `--ctx-size` for llama.cpp.
- When in doubt, enter a smaller size, but not below `16000`. Bosco will only summarise the conversation sooner.

Below `8192`, the Coordinator cannot answer: start your server again with a larger context.

You can correct it in **« Administration »**, **« Modèles »** (models), **« Contexte »** (context) field. An open conversation takes the new size at your next message.

One model is enough. Take a model that can use tools: Bosco needs them to create tasks and propose workflows.

## 3. « Parlez au Coordinateur »

This step means “talk to the Coordinator”.

1. Check the provider and the model shown.
2. Click **« Parler au Coordinateur »**.

An empty conversation opens. Write a first message, for example:

> Hello, what can you do for me?

Each answer is a call to your provider, who may bill you for it. Bosco shows no price.

## Check the time zone

Bosco uses Paris time until you choose another one.

1. Open **« Administration »**, then **« Réglages »** (settings).
2. In **« Fuseau horaire »** (time zone), choose yours.

Do it before you create a workflow: a schedule you already approved keeps the time zone written in it.

## Add other models later

Open **« Administration »**. **« Fournisseurs »** (providers) manages connections and keys, **« Modèles »** (models) the available models, **« Rôles »** (roles) the model used by default. With its initial permissions, the Coordinator cannot do this for you.

Next: [find your way around the page](screens.md).
