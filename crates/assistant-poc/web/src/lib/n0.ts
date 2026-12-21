/**
 * Plain-French reading of a workflow step condition ("when"), for the owner. The condition itself is an N0 expression
 * (a Python subset, crates/assistant-core/src/n0/syntax.rs) that only the server evaluates; this file never runs it.
 *
 * It reads a deliberately small part of N0: comparisons between one `fields.<name>` and one literal, joined with
 * `and` / `or` and parentheses. Anything else (calls, `not`, chained comparisons, two fields compared, arithmetic,
 * a string compared with < or >, a type the schema contradicts…) makes the whole condition unsupported: the caller
 * then shows "Condition à vérifier" and the exact text, never a sentence that leaves a part out.
 *
 * The lexer follows the server's rules where they matter for meaning: strings in ' or " with the escapes \\ \' \" \n
 * \r \t only, decimal integers without a leading zero, ASCII names. Keywords inside a string stay text.
 */

export type Condition =
  | { kind: "test"; text: string }
  | { kind: "all" | "any"; items: Condition[] }

export type Reading = { ok: true; condition: Condition } | { ok: false; reason: string }

/** The property types a workflow schema declares, by field name ("string", "number"…); empty when unknown. */
export type FieldTypes = Record<string, string[]>

// The server's own ceilings (syntax.rs CEILING); beyond them it refuses the text, so it is not read here either.
const MAX_BYTES = 4096
const MAX_TOKENS = 128
const MAX_NESTING = 16

type Tok =
  | { t: "name"; v: string }
  | { t: "int"; v: number }
  | { t: "str"; v: string }
  | { t: "op"; v: string }
  | { t: "end" }

class Unsupported extends Error {}
const no = (reason: string): never => { throw new Unsupported(reason) }

const OPS = ["==", "!=", "<=", ">=", "<", ">", "(", ")", "[", "]", ",", "."]
const ESCAPES: Record<string, string> = { "\\": "\\", "'": "'", '"': '"', n: "\n", r: "\r", t: "\t" }

function lex(text: string): Tok[] {
  if (new TextEncoder().encode(text).length > MAX_BYTES) no("expression trop longue")
  if (/^[ \t]/.test(text)) no("espace en tête")
  const out: Tok[] = []
  let depth = 0
  let i = 0
  while (i < text.length) {
    const c = text[i]
    if (c === " " || c === "\t") { i++; continue }
    if (c === "\n" || c === "\r") {
      // Trailing newlines are accepted by the server; one inside the text is not read here.
      if (/^[\s]*$/.test(text.slice(i))) break
      no("retour à la ligne")
    }
    if (c === "'" || c === '"') {
      if (text.startsWith(c.repeat(3), i)) no("chaîne entre triples guillemets")
      let v = ""
      let j = i + 1
      for (;;) {
        if (j >= text.length) no("chaîne non terminée")
        const d = text[j]
        if (d === "\n" || d === "\r" || d === "\0") no("caractère interdit dans une chaîne")
        if (d === "\\") {
          const e = text[j + 1]
          if (e === undefined || !(e in ESCAPES)) no("échappement non pris en charge")
          v += ESCAPES[e]
          j += 2
          continue
        }
        if (d === c) break
        v += d
        j++
      }
      out.push({ t: "str", v })
      i = j + 1
    } else if (c >= "0" && c <= "9") {
      const m = /^\d+/.exec(text.slice(i))![0]
      const next = text[i + m.length]
      if ((m.length > 1 && m[0] === "0") || (next !== undefined && /[.\w]/.test(next))) no("nombre non entier")
      const n = Number(m)
      if (!Number.isSafeInteger(n)) no("nombre trop grand")
      out.push({ t: "int", v: n })
      i += m.length
    } else if (/[A-Za-z_]/.test(c)) {
      const m = /^[A-Za-z_][A-Za-z0-9_]*/.exec(text.slice(i))![0]
      const next = text[i + m.length]
      if (next !== undefined && (/\p{L}|\p{N}/u.test(next) || next === "'" || next === '"')) no("nom ou préfixe de chaîne")
      out.push({ t: "name", v: m })
      i += m.length
    } else {
      const op = OPS.find((o) => text.startsWith(o, i))
      if (!op) no(`caractère « ${c} »`)
      if (op === "(" || op === "[") { depth++; if (depth > MAX_NESTING) no("trop de parenthèses imbriquées") }
      if (op === ")" || op === "]") { depth--; if (depth < 0) no("parenthèse fermante en trop") }
      out.push({ t: "op", v: op! })
      i += op!.length
    }
    if (out.length > MAX_TOKENS) no("expression trop longue")
  }
  if (depth !== 0) no("parenthèse non fermée")
  out.push({ t: "end" })
  return out
}

/** An operand: one field of the event, or one literal. Nothing else is read. */
type Operand =
  | { k: "field"; name: string }
  | { k: "str"; v: string }
  | { k: "int"; v: number }
  | { k: "list"; items: ({ k: "str"; v: string } | { k: "int"; v: number })[] }

type CmpOp = "==" | "!=" | "<" | "<=" | ">" | ">=" | "in" | "not in"

type Node =
  | { n: "cmp"; op: CmpOp; left: Operand; right: Operand }
  | { n: "and" | "or"; items: Node[] }

const KEYWORDS = new Set(["False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
  "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
  "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield"])

class Parser {
  private pos = 0
  constructor(private toks: Tok[]) {}
  private peek(o = 0) { return this.toks[Math.min(this.pos + o, this.toks.length - 1)] }
  private isOp(v: string, o = 0) { const t = this.peek(o); return t.t === "op" && t.v === v }
  private isKw(v: string, o = 0) { const t = this.peek(o); return t.t === "name" && t.v === v }
  private eatOp(v: string) { if (!this.isOp(v)) no(`« ${v} » attendu`); this.pos++ }

  parse(): Node {
    const e = this.or()
    if (this.peek().t !== "end") no("suite non reconnue")
    return e
  }

  private join(kind: "and" | "or", items: Node[]): Node {
    // a and (b and c) is the same test as a and b and c: one flat list keeps the sentence short. Mixed and/or stays
    // nested, so the grouping the server applies is the grouping shown.
    const flat = items.flatMap((x) => (x.n === kind ? x.items : [x]))
    return flat.length === 1 ? flat[0] : { n: kind, items: flat }
  }

  private or(): Node {
    const items = [this.and()]
    while (this.isKw("or")) { this.pos++; items.push(this.and()) }
    return this.join("or", items)
  }

  private and(): Node {
    const items = [this.unit()]
    while (this.isKw("and")) { this.pos++; items.push(this.unit()) }
    return this.join("and", items)
  }

  private unit(): Node {
    if (this.isKw("not") && !this.isKw("in", 1)) no("négation « not »")
    // A parenthesis opens a group of conditions; a group never stands as an operand of a comparison here.
    if (this.isOp("(")) {
      this.pos++
      const inner = this.or()
      this.eatOp(")")
      return inner
    }
    return this.comparison()
  }

  private comparison(): Node {
    const left = this.operand()
    const op = this.cmpOp()
    if (!op) no("une valeur seule n’est pas une condition lue ici")
    const right = this.operand()
    if (this.cmpOp(true)) no("comparaison enchaînée")
    return { n: "cmp", op: op!, left, right }
  }

  private cmpOp(peekOnly = false): CmpOp | null {
    const t = this.peek()
    let op: CmpOp | null = null
    let len = 1
    if (t.t === "op" && ["==", "!=", "<", "<=", ">", ">="].includes(t.v)) op = t.v as CmpOp
    else if (this.isKw("in")) op = "in"
    else if (this.isKw("not") && this.isKw("in", 1)) { op = "not in"; len = 2 }
    else if (this.isKw("is")) no("opérateur « is »")
    if (op && !peekOnly) this.pos += len
    return op
  }

  private literal(): { k: "str"; v: string } | { k: "int"; v: number } {
    const t = this.peek()
    if (t.t === "str") { this.pos++; return { k: "str", v: t.v } }
    if (t.t === "int") { this.pos++; return { k: "int", v: t.v } }
    return no("valeur non reconnue")
  }

  private operand(): Operand {
    const t = this.peek()
    if (t.t === "name") {
      if (t.v !== "fields") no(KEYWORDS.has(t.v) ? `mot-clé « ${t.v} »` : `nom « ${t.v} »`)
      this.pos++
      this.eatOp(".")
      const f = this.peek()
      if (f.t !== "name" || KEYWORDS.has(f.v)) no("nom de champ attendu")
      this.pos++
      // fields.a.b, fields.x[0] and method calls are outside what this reading covers.
      if (this.isOp(".") || this.isOp("[") || this.isOp("(")) no("accès imbriqué ou appel")
      return { k: "field", name: (f as { v: string }).v }
    }
    if (this.isOp("[")) {
      this.pos++
      const items: ({ k: "str"; v: string } | { k: "int"; v: number })[] = []
      while (!this.isOp("]")) {
        items.push(this.literal())
        if (this.isOp(",")) this.pos++
        else if (!this.isOp("]")) no("liste mal formée")
      }
      this.pos++
      if (items.length === 0) no("liste vide")
      return { k: "list", items }
    }
    const lit = this.literal()
    if (this.isOp(".") || this.isOp("[") || this.isOp("(")) no("méthode ou index sur une valeur")
    return lit
  }
}

const FIELD_FR: Record<string, string> = {
  subject: "l’objet", sender: "l’expéditeur", amount: "le montant", vendor: "le fournisseur", currency: "la devise",
  due_date: "la date d’échéance", title: "le titre", task_id: "la tâche",
}
export const fieldLabel = (name: string) => FIELD_FR[name] ?? `le champ « ${name} »`

/** A string literal as the owner should read it: between French quotes, control characters made visible. */
const quote = (v: string) => `« ${v.replace(/\\/g, "\\\\").replace(/\n/g, "\\n").replace(/\r/g, "\\r").replace(/\t/g, "\\t")} »`
const num = (v: number) => new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 0, useGrouping: true }).format(v)
const lit = (o: { k: "str"; v: string } | { k: "int"; v: number }) => (o.k === "str" ? quote(o.v) : num(o.v))

const FLIP: Partial<Record<CmpOp, CmpOp>> = { "<": ">", "<=": ">=", ">": "<", ">=": "<=", "==": "==", "!=": "!=" }
const NUMERIC: Record<string, string> = { "<": "est inférieur à", "<=": "est inférieur ou égal à", ">": "est supérieur à", ">=": "est supérieur ou égal à" }

function test(node: Extract<Node, { n: "cmp" }>, types: FieldTypes): string {
  let { op, left, right } = node
  const declared = (name: string) => types[name] ?? []
  const isText = (name: string) => declared(name).length > 0 && declared(name).every((t) => t === "string")
  const isNumber = (name: string) => declared(name).length > 0 && declared(name).every((t) => t === "number" || t === "integer")

  if (op === "in" || op === "not in") {
    const neg = op === "not in"
    // 'text' in fields.subject: a substring test.
    if (left.k === "str" && right.k === "field") {
      if (isNumber(right.name)) no("texte cherché dans un nombre")
      return `${fieldLabel(right.name)} ${neg ? "ne contient pas" : "contient"} ${quote(left.v)}`
    }
    // fields.sender in ['a', 'b']: equal to one of the values.
    if (left.k === "field" && right.k === "list") {
      const strs = right.items.every((x) => x.k === "str")
      const ints = right.items.every((x) => x.k === "int")
      if (!strs && !ints) no("liste de types mélangés")
      if (strs && isNumber(left.name)) no("nombre comparé à du texte")
      if (ints && isText(left.name)) no("texte comparé à un nombre")
      const values = right.items.map(lit)
      if (values.length === 1) return `${fieldLabel(left.name)} ${neg ? "n’est pas" : "est exactement"} ${values[0]}`
      return `${fieldLabel(left.name)} ${neg ? "n’est aucune de ces valeurs" : "est l’une de ces valeurs"} : ${values.join(", ")}`
    }
    return no("forme de « in » non reconnue")
  }

  // A literal on the left reads the other way round: 100 < fields.amount is fields.amount > 100.
  if (left.k !== "field" && right.k === "field") { [left, right] = [right, left]; op = FLIP[op]! }
  if (left.k !== "field") no("aucun champ comparé")
  if (right.k === "field") no("deux champs comparés")
  if (right.k === "list") no("liste hors de « in »")
  const field = (left as { name: string }).name
  const value = right as { k: "str"; v: string } | { k: "int"; v: number }

  if (op === "==" || op === "!=") {
    if (value.k === "str" && isNumber(field)) no("nombre comparé à du texte")
    if (value.k === "int" && isText(field)) no("texte comparé à un nombre")
    if (value.k === "str") return `${fieldLabel(field)} ${op === "==" ? "est exactement" : "n’est pas"} ${quote(value.v)}`
    return `${fieldLabel(field)} ${op === "==" ? "est égal à" : "est différent de"} ${num(value.v)}`
  }
  // <, <=, >, >= : numbers only. A string order (alphabetical, case-sensitive) is not something to sum up in a word.
  if (value.k !== "int") return no("ordre entre textes")
  if (isText(field)) no("texte comparé à un nombre")
  return `${fieldLabel(field)} ${NUMERIC[op]} ${num(value.v)}`
}

function build(node: Node, types: FieldTypes): Condition {
  if (node.n === "cmp") return { kind: "test", text: test(node, types) }
  return { kind: node.n === "and" ? "all" : "any", items: node.items.map((x) => build(x, types)) }
}

/** The declared property types of a workflow schema, as the server sent it; nothing is guessed. */
export function fieldTypes(schema: unknown): FieldTypes {
  const obj = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
  if (!obj(schema) || !obj(schema.properties)) return {}
  const out: FieldTypes = {}
  for (const [name, p] of Object.entries(schema.properties)) {
    const t = obj(p) ? p.type : undefined
    const list = typeof t === "string" ? [t] : Array.isArray(t) ? t.filter((x): x is string => typeof x === "string") : []
    if (list.length) out[name] = list
  }
  return out
}

/** Reads one condition; never throws. Unsupported means: show the exact text and say it must be checked. */
export function readCondition(text: unknown, types: FieldTypes = {}): Reading {
  if (typeof text !== "string" || text.trim() === "") return { ok: false, reason: "condition vide ou illisible" }
  try {
    return { ok: true, condition: build(new Parser(lex(text)).parse(), types) }
  } catch (e) {
    if (e instanceof Unsupported) return { ok: false, reason: e.message }
    return { ok: false, reason: "lecture impossible" }
  }
}

/** One line of text for a condition, for tests and short places: groups of mixed and/or are bracketed. */
export function conditionText(c: Condition, top = true): string {
  if (c.kind === "test") return c.text
  const inner = c.items.map((x) => conditionText(x, false)).join(c.kind === "all" ? " et " : " ou ")
  return top ? inner : `(${inner})`
}
