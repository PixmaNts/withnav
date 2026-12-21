import { describe, expect, it } from "vitest"
import { conditionText, fieldTypes, readCondition, type FieldTypes } from "./n0"

const read = (text: string, types?: FieldTypes) => {
  const r = readCondition(text, types)
  return r.ok ? conditionText(r.condition) : null
}

describe("readCondition: supported forms", () => {
  it("reads a substring test on the subject", () => {
    expect(read("'Relevé de compte disponible' in fields.subject")).toBe("l’objet contient « Relevé de compte disponible »")
    expect(read('"Relevé" not in fields.subject')).toBe("l’objet ne contient pas « Relevé »")
  })

  it("reads equality and difference on text and numbers", () => {
    expect(read("fields.sender == 'info@banque.example'")).toBe("l’expéditeur est exactement « info@banque.example »")
    expect(read("'info@banque.example' == fields.sender")).toBe("l’expéditeur est exactement « info@banque.example »")
    expect(read("fields.sender != 'x'")).toBe("l’expéditeur n’est pas « x »")
    expect(read("fields.amount == 100")).toBe("le montant est égal à 100")
    expect(read("fields.amount != 0")).toBe("le montant est différent de 0")
  })

  it("reads every numeric order, and flips a literal written on the left", () => {
    expect(read("fields.amount > 100")).toBe("le montant est supérieur à 100")
    expect(read("fields.amount >= 100")).toBe("le montant est supérieur ou égal à 100")
    expect(read("fields.amount < 50")).toBe("le montant est inférieur à 50")
    expect(read("fields.amount <= 50")).toBe("le montant est inférieur ou égal à 50")
    expect(read("100 < fields.amount")).toBe("le montant est supérieur à 100")
    expect(read("100 >= fields.amount")).toBe("le montant est inférieur ou égal à 100")
  })

  it("reads membership in a list of literals", () => {
    expect(read("fields.sender in ['a@x.example', 'b@x.example']")).toBe("l’expéditeur est l’une de ces valeurs : « a@x.example », « b@x.example »")
    expect(read("fields.sender not in ['a']")).toBe("l’expéditeur n’est pas « a »")
    expect(read("fields.amount in [1, 2,]")).toBe("le montant est l’une de ces valeurs : 1, 2")
  })

  it("names an unknown field without inventing a meaning", () => {
    expect(read("fields.priority == 'haute'")).toBe("le champ « priority » est exactement « haute »")
  })

  it("keeps and/or precedence: and binds tighter than or", () => {
    const r = readCondition("fields.amount > 100 or 'x' in fields.subject and fields.sender == 'a'")
    expect(r.ok && r.condition).toEqual({ kind: "any", items: [
      { kind: "test", text: "le montant est supérieur à 100" },
      { kind: "all", items: [{ kind: "test", text: "l’objet contient « x »" }, { kind: "test", text: "l’expéditeur est exactement « a »" }] },
    ] })
  })

  it("keeps the grouping parentheses impose, and flattens a group of the same operator", () => {
    const r = readCondition("(fields.amount > 100 or fields.amount < 5) and fields.sender == 'a'")
    expect(r.ok && r.condition).toEqual({ kind: "all", items: [
      { kind: "any", items: [{ kind: "test", text: "le montant est supérieur à 100" }, { kind: "test", text: "le montant est inférieur à 5" }] },
      { kind: "test", text: "l’expéditeur est exactement « a »" },
    ] })
    expect(read("fields.amount > 1 and (fields.amount < 9 and (fields.sender == 'a'))"))
      .toBe("le montant est supérieur à 1 et le montant est inférieur à 9 et l’expéditeur est exactement « a »")
    expect(read("((fields.amount > 1))")).toBe("le montant est supérieur à 1")
  })

  it("keeps keywords, operators and quotes inside a string as text", () => {
    expect(read("'a and b or c' in fields.subject")).toBe("l’objet contient « a and b or c »")
    expect(read("'x in y == 3 (' in fields.subject")).toBe("l’objet contient « x in y == 3 ( »")
    expect(read("'l\\'été' in fields.subject")).toBe("l’objet contient « l'été »")
    expect(read('"dit \\"oui\\"" in fields.subject')).toBe("l’objet contient « dit \"oui\" »")
    expect(read("'a\\nb' in fields.subject")).toBe("l’objet contient « a\\nb »")
  })

  it("treats injection-like text as plain data", () => {
    expect(read("'<img src=x onerror=alert(1)>' in fields.subject")).toBe("l’objet contient « <img src=x onerror=alert(1)> »")
    expect(read("'\\'); DROP TABLE x; --' in fields.subject")).toBe("l’objet contient « '); DROP TABLE x; -- »")
  })
})

describe("readCondition: everything else is unsupported, never partly read", () => {
  const unsupported = [
    "fields.amount", // a bare value
    "not 'x' in fields.subject",
    "fields.amount > 1 and not fields.amount > 5",
    "1 < fields.amount < 5", // chained
    "fields.amount > fields.total", // two fields
    "fields.subject > 'abc'", // string order
    "fields.subject.lower() == 'x'",
    "len(fields.subject) > 3",
    "fields.amount + 1 > 3",
    "fields.amount > -5",
    "fields.amount > 1.5",
    "fields.amount > 01",
    "fields.subject in 'abc'", // field inside a literal
    "fields.subject is None",
    "fields.x == True",
    "other.subject == 'x'",
    "fields.a.b == 'x'",
    "fields['subject'] == 'x'",
    "fields.amount in [1, 'a']",
    "fields.amount in []",
    "(fields.amount) > 3",
    "fields.amount > 1 and",
    "fields.amount > 1 or or fields.amount < 2",
    "(fields.amount > 1",
    "fields.amount > 1)",
    "'x' in fields.subject # comment",
    "'unterminated in fields.subject",
    "'bad \\x escape' in fields.subject",
    "'''x''' in fields.subject",
    " fields.amount > 1",
    "fields.amount > 1\nor fields.amount < 0",
    "f'x' in fields.subject",
    "__import__('os')",
    "fields.amount > 1 if fields.amount else fields.amount < 0",
    "",
    "   ",
  ]
  it.each(unsupported)("%j", (text) => {
    expect(readCondition(text).ok).toBe(false)
  })

  it("refuses non-strings and oversized expressions", () => {
    expect(readCondition(null).ok).toBe(false)
    expect(readCondition(42).ok).toBe(false)
    expect(readCondition(`'${"a".repeat(5000)}' in fields.subject`).ok).toBe(false)
    expect(readCondition(Array.from({ length: 70 }, () => "fields.amount > 1").join(" and ")).ok).toBe(false)
    expect(readCondition(`${"(".repeat(17)}fields.amount > 1${")".repeat(17)}`).ok).toBe(false)
  })

  it("accepts trailing newlines, as the server does", () => {
    expect(read("fields.amount > 1\n")).toBe("le montant est supérieur à 1")
  })
})

describe("declared field types guard the reading", () => {
  const types = fieldTypes({ type: "object", properties: { amount: { type: "number" }, subject: { type: "string" }, vendor: { type: ["string", "null"] } } })
  it("reads the schema", () => {
    expect(types).toEqual({ amount: ["number"], subject: ["string"], vendor: ["string", "null"] })
    expect(fieldTypes(null)).toEqual({})
  })
  it("refuses comparisons the declared type contradicts", () => {
    expect(readCondition("fields.subject > 3", types).ok).toBe(false)
    expect(readCondition("fields.subject == 3", types).ok).toBe(false)
    expect(readCondition("fields.amount == 'cent'", types).ok).toBe(false)
    expect(readCondition("'1' in fields.amount", types).ok).toBe(false)
    expect(readCondition("fields.amount in ['a']", types).ok).toBe(false)
    expect(read("fields.amount >= 100", types)).toBe("le montant est supérieur ou égal à 100")
    expect(read("'x' in fields.subject", types)).toBe("l’objet contient « x »")
  })
})
