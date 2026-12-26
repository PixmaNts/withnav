import { expect, it } from "vitest";
import { migratedValue } from "./storage";
import { crewId, crewLabel } from "../components/Crew";
import { authorOf } from "../session/reducer";

it.each(["theme", "token", "expanded-workspaces"])("migrates %s on first read", (suffix) => {
  const values = new Map([[`navai.${suffix}`, "saved"]]);
  const storage = { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); }, removeItem: (key: string) => { values.delete(key); } };
  expect(migratedValue(storage, `withnav.${suffix}`, `navai.${suffix}`)).toBe("saved");
  expect(values.get(`withnav.${suffix}`)).toBe("saved");
  expect(values.has(`navai.${suffix}`)).toBe(false);
});
it.each(["driver", "captain", "captain:main"])("recognizes %s as Captain", (source) => expect(authorOf(source)).toBe("captain"));
it.each([["build", "nav"], ["plan", "nav"], ["explore", "vigie"], ["librarian", "vigie"], ["review", "lux"], ["oracle", "lux"], ["explorer", "mousse"], ["driver", "captain"]])("maps %s to %s", (old, current) => expect(crewId(old)).toBe(current));
it.each(["nav", "vigie", "lux", "mousse", "cartographe", "sondeur", "captain"])("labels %s with a role", (id) => expect(crewLabel(id)).toContain(" · The "));
