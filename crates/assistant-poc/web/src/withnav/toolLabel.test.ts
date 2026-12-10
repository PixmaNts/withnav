import { describe, expect, it } from "vitest"
import { alwaysFr, describeTool, isProposalTool, parseToolName, reasonFr } from "./toolLabel"

const NAMES = /\b(state|mail_read|mail_ask|workflow_list|workflow_propose|task_done|task_reopen|workflow_enable|workflow_disable|workflow_replay|transform|listAccounts|listFolders|searchMessages|getMessage|read|write|edit|grep|glob|fetch|bash|ask|skill)\b|mcp__/

// Every requested tool, with the arguments its schema names; each row: wire name, args, label, summary.
const CASES: [string, unknown, string, string][] = [
  ["mcp__poc__state", {}, "État du prototype", "Tâches, workflows et mails enregistrés"],
  ["mcp__poc__mail_read", { days: 7, limit: 20 }, "Lecture des mails", "7 derniers jours · 20 au plus"],
  ["mcp__poc__mail_ask", { question: "Combien de factures ce mois-ci ?" }, "Question sur les mails", "« Combien de factures ce mois-ci ? »"],
  ["mcp__poc__workflow_list", {}, "Liste des workflows", "Workflows enregistrés"],
  ["mcp__poc__workflow_propose", { message: "Quand un mail est une facture, crée une tâche" }, "Proposition de workflow", "« Quand un mail est une facture, crée une tâche »"],
  ["mcp__poc__task_done", { task_id: "t-1" }, "Clôture d’une tâche", "Une tâche"],
  ["mcp__poc__task_reopen", { task_id: "t-1" }, "Réouverture d’une tâche", "Une tâche"],
  ["mcp__poc__workflow_enable", { workflow_id: "w-1" }, "Réactivation d’un workflow", "Un workflow"],
  ["mcp__poc__workflow_disable", { workflow_id: "w-1" }, "Mise en pause d’un workflow", "Un workflow"],
  ["mcp__poc__workflow_replay", {}, "Rejeu des workflows", "Tous les workflows actifs, sur les mails enregistrés"],
  ["transform", { code: "result = sum(data)", input: [1, 2] }, "Calcul sur des données", "Petit programme local sur les données fournies"],
  ["mcp__thunderbird__listAccounts", {}, "Comptes de messagerie", "Comptes configurés dans Thunderbird"],
  ["mcp__thunderbird__listFolders", { folderPath: "imap://a@b/INBOX" }, "Dossiers de messagerie", "Sous-dossiers d’un dossier"],
  ["mcp__thunderbird__searchMessages", { query: "facture", startDate: "2026-12-03T00:00:00Z", endDate: "2026-12-10T00:00:00Z", maxResults: 50, folderPath: "imap://a@b/INBOX" }, "Recherche de mails", "« facture » · du 3 déc. au 10 déc. · 50 au plus"],
  ["mcp__thunderbird__getMessage", { messageId: "<x@y>", folderPath: "imap://a@b/INBOX" }, "Lecture d’un mail", "Un mail de la boîte"],
  ["read", { path: "/home/owner/.assistant/notes.md" }, "Lecture d’un fichier", "~/.assistant/notes.md"],
  ["write", { path: "/home/owner/.assistant/a.csv", content: "SECRET CONTENT" }, "Écriture d’un fichier", "~/.assistant/a.csv"],
  ["edit", { path: "/home/owner/.assistant/a.md", old_string: "x", new_string: "y" }, "Modification d’un fichier", "~/.assistant/a.md"],
  ["grep", { pattern: "TODO", path: "/home/owner/.assistant" }, "Recherche dans les fichiers", "« TODO » · dans ~/.assistant"],
  ["glob", { pattern: "**/*.md" }, "Recherche de fichiers", "« **/*.md »"],
  ["fetch", { url: "https://acme.example/factures?token=sk-secret" }, "Lecture d’une page web", "acme.example"],
  ["bash", { command: "ls -la ~/.assistant" }, "Commande", "ls -la ~/.assistant"],
  ["ask", { question: "Quel compte utiliser ?" }, "Question pour vous", "« Quel compte utiliser ? »"],
  ["skill", { name: "factures" }, "Compétence", "« factures »"],
]

describe("tool labels", () => {
  it.each(CASES)("%s", (name, args, label, summary) => {
    const d = describeTool(name, args)
    expect(d).toEqual({ label, summary })
    expect(`${d.label} ${d.summary}`).not.toMatch(/sk-secret|SECRET CONTENT|imap:|<x@y>|t-1|w-1|result = /)
  })

  it("matches bare prototype and Thunderbird names, and any server prefix", () => {
    expect(describeTool("mail_read", { days: 3 }).label).toBe("Lecture des mails")
    expect(describeTool("mcp__mail2__searchMessages", {}).label).toBe("Recherche de mails")
    expect(describeTool("getMessage", {}).label).toBe("Lecture d’un mail")
  })

  it("never takes another server's tool for a WithNav one, nor a partial suffix for a known tool", () => {
    expect(describeTool("mcp__files__read", { path: "/etc/passwd" })).toEqual({ label: "Action", summary: "Outil d’un service connecté" })
    expect(describeTool("unread", {}).label).toBe("Action")
    expect(describeTool("mail_read_all", {}).label).toBe("Action")
    expect(describeTool("toString", {}).label).toBe("Action")
    expect(describeTool("__proto__", {}).label).toBe("Action")
    expect(describeTool("frobnicate", { a: 1 })).toEqual({ label: "Action", summary: "Outil du coordinateur" })
  })

  it("survives missing or malformed arguments with a generic summary", () => {
    for (const args of [undefined, null, "texte", 42, [], { days: "sept", limit: -1, question: 3, path: {} }]) {
      for (const [name] of CASES) {
        const d = describeTool(name, args)
        expect(d.label.length).toBeGreaterThan(0)
        expect(d.summary.length).toBeGreaterThan(0)
        expect(`${d.label} ${d.summary}`).not.toMatch(NAMES)
      }
    }
  })

  it("caps long free text and uses names for known ids", () => {
    expect(describeTool("mail_ask", { question: "a".repeat(300) }).summary.length).toBeLessThan(90)
    const lookup = { task: (id: string) => (id === "t-1" ? "Payer Acme" : null), workflow: () => null }
    expect(describeTool("task_done", { task_id: "t-1" }, lookup).summary).toBe("« Payer Acme »")
  })

  it("splits MCP wire names, and keeps the proposal card to the prototype's server", () => {
    expect(parseToolName("mcp__poc__workflow_propose")).toEqual({ server: "poc", tool: "workflow_propose" })
    expect(parseToolName("mcp__thunderbird__get_message_v2")).toEqual({ server: "thunderbird", tool: "get_message_v2" })
    expect(parseToolName("mcp__broken")).toEqual({ server: null, tool: "mcp__broken" })
    expect(isProposalTool("workflow_propose")).toBe(true)
    expect(isProposalTool("mcp__poc__workflow_propose")).toBe(true)
    expect(isProposalTool("mcp__other__workflow_propose")).toBe(false)
    expect(isProposalTool("propose_workflow")).toBe(false)
  })
})

describe("permission wording", () => {
  it("translates only the server's known English reason", () => {
    expect(reasonFr("no permission rule covers this call")).toBe("Aucune règle ne couvre cette action")
    expect(reasonFr("  no permission rule covers this call ")).toBe("Aucune règle ne couvre cette action")
    expect(reasonFr("Sensitive credential/key access requires a typed driver decision")).toBeNull()
    expect(reasonFr("toString")).toBeNull()
  })

  it.each([
    ["Always (global): mcp__thunderbird__listAccounts *", "Toujours autoriser « Comptes de messagerie » (Thunderbird), sans redemander"],
    ["Always (project): bash git push *", "Toujours autoriser « Commande » pour « git push * » dans ce projet, sans redemander"],
    ["Always (agent): mcp__poc__mail_read *", "Toujours autoriser « Lecture des mails » (prototype) pour cet agent, sans redemander"],
    ["Always (project): write /home/owner/.assistant/*", "Toujours autoriser « Écriture d’un fichier » pour « ~/.assistant/* » dans ce projet, sans redemander"],
    ["Always (global): mcp__mystery__thing *", "Toujours autoriser selon la règle proposée par le serveur, sans redemander"],
    ["Always (global): bash ls *; bash cat *", "Toujours autoriser selon la règle proposée par le serveur, sans redemander"],
    ["Always: (global) bash ls *; (project) write x", "Toujours autoriser selon la règle proposée par le serveur, sans redemander"],
    ["Always (global): validate skill factures at this version", "Toujours autoriser selon la règle proposée par le serveur, sans redemander"],
    ["anything else", "Toujours autoriser selon la règle proposée par le serveur, sans redemander"],
  ])("%s", (label, text) => {
    expect(alwaysFr(label)).toBe(text)
  })
})
