# Open the page and connect a model

At the end of this page, Bosco answers you.

## 1. Open the page

A browser must be **paired**, that is, recognised by Bosco. For this, Bosco gives a link that works only once.

1. On Bosco’s machine, ask for a link:

   ```sh
   ~/bosco-home/bin/current/bosco --home ~/bosco-home pair
   ```

2. Copy the address shown after `open`. It looks like `http://127.0.0.1:8711/#pair=…`.
3. Open it in your browser, within five minutes.

The browser stays connected for 30 days. If you read **« Appairage refusé »** (pairing refused), the link has expired or was already used: ask for another one.

**Bosco is on a server?** The address `127.0.0.1` works only on the machine itself. From your computer, open an SSH tunnel, leave it open, then open the link:

```sh
ssh -L 8711:127.0.0.1:8711 you@your-server
```

For a phone, a password or an `https` address, see [Access](sign-in.md).

## 2. Connect a model

The page guides you through three steps. Until they are done, only **« Administration »** (administration) stays available.

### « Connectez un fournisseur »

A **provider** is the service that runs the AI model.

1. Choose yours: OpenAI, Anthropic, Google Gemini, Mistral, OpenRouter, DeepSeek, Groq, or a server of your own (Ollama, llama.cpp, LM Studio, LiteLLM, OmniRoute).
2. Create an API key on the provider’s website and paste it. Ollama, llama.cpp and LM Studio do not ask for one.
3. If an **« Adresse »** (address) field appears, enter your server’s address.
4. Click **« Tester la connexion »** (test the connection), then **« Continuer »** (continue).

The test only asks for the list of models. It costs nothing with the usual providers.

The key is written in plain text in `~/bosco-home/config/auth.json`, a file only you can read. The page never shows it again.

### « Choisissez un modèle »

1. Search for a model and select it. Take one that can use tools: Bosco needs them.
2. If the **« Taille du contexte »** (size of the context) field appears, fill it in, for example `128000`.
3. Click « Continuer ».

The **size of the context** is all the model can read at once, counted in tokens. For an online service, it is on the model’s page. For a server of your own, it is the one you started it with (`OLLAMA_CONTEXT_LENGTH` for Ollama, `--ctx-size` for llama.cpp).

When in doubt, enter a smaller size, but not below `16000`. Below `8192`, Bosco cannot answer. You can correct it in « Administration », **« Modèles »** (models), **« Contexte »** (context) field.

### « Parlez à Bosco »

Click **« Parler à Bosco »** (talk to Bosco), then write:

> Hello, what can you do for me?

Each answer is a call to your provider, who may bill you for it. Bosco shows no price.

## 3. Choose your time zone

Bosco uses Paris time until you choose another one. Open « Administration », **« Réglages »** (settings), then **« Fuseau horaire »** (time zone).

Do it before you create a workflow: a schedule you already approved keeps the time zone written in it.

## 4. Find your way around

The page has six **views**, in the navigation bar.

| View | You go there to |
|---|---|
| **« Aujourd’hui »** (today) | See what is waiting for you: proposals, questions, your tasks, your reminders. |
| **« Travail »** (work) | Follow tasks, scheduled tasks and reminders. |
| **« Workflows »** (workflows) | Read a workflow and its runs, pause it. |
| **« Conversation »** (conversation) | Talk to a persona. |
| **« Personas »** (personas) | Set the role, model and rights of each persona. |
| « Administration » (administration) | Models, secrets, devices, backups, Telegram. |

**Start with « Aujourd’hui ».** The number next to its name counts what waits for an action from you.

- Your apps have a bar of their own, apart from the views: see [Apps](apps.md).
- The page reloads its data every 30 seconds. **« Actualiser »** (refresh) does it right away.
- On a wide screen, **« Chat à côté »** (chat on the side) keeps a conversation in view next to the other views.
- The **« Thème »** (theme) button sets the colours, light or dark mode and the place of the bars. These choices stay in this browser.
- On a phone, the views are tabs at the bottom. There, « Conversation » is called « Chat » and « Administration » is called « Admin ».

## Add other models

« Administration » has three entries for that: **« Fournisseurs »** (providers) for connections and keys, « Modèles » for the available models, **« Rôles »** (roles) for the one used by default.

Next: [first conversation, first workflow](first-workflow.md).
