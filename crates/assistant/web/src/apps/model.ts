/**
 * The owner's arrangement of his pages: an ordered list of pages and of folders of one level. A page the list names and
 * that is not there now stays where it is, unseen, so that it finds its place when it comes back.
 */
export type Folder = { folder: string; name: string; pages: string[] }
export type Item = { page: string } | Folder
export type Arrangement = { items: Item[] }

export const isFolder = (item: Item): item is Folder => "folder" in item
export const keyOf = (item: Item) => (isFolder(item) ? item.folder : item.page)

/** The list with the pages it does not name yet at its end. */
export function settle<A extends Arrangement>(a: A, pages: string[]): A {
  const named = new Set(a.items.flatMap((i): string[] => (isFolder(i) ? i.pages : [i.page])))
  return { ...a, items: [...a.items, ...pages.filter((p) => !named.has(p)).map((page) => ({ page }))] }
}

export const folderOf = (items: Item[], page: string) => items.find((i): i is Folder => isFolder(i) && i.pages.includes(page))

const without = (items: Item[], page: string): Item[] => items.flatMap((i): Item[] => (isFolder(i) ? [{ ...i, pages: i.pages.filter((p) => p !== page) }] : i.page === page ? [] : [i]))
const inFolder = (items: Item[], id: string, pages: (was: string[]) => string[]) => items.map((i) => (isFolder(i) && i.folder === id ? { ...i, pages: pages(i.pages) } : i))
const insert = <T,>(list: T[], at: number, ...what: T[]) => [...list.slice(0, at), ...what, ...list.slice(at)]

const has = (items: Item[], key: string) => items.some((i) => keyOf(i) === key) || !!folderOf(items, key)

/** Puts a page in a folder, or with `null` takes it out, just after the folder it leaves. */
export function put<A extends Arrangement>(a: A, page: string, folder: string | null): A {
  const from = folderOf(a.items, page)
  // A folder deleted in the meantime takes nothing.
  if ((from?.folder ?? null) === folder || !has(a.items, page) || folder && !a.items.some((i) => isFolder(i) && i.folder === folder)) return a
  const items = without(a.items, page)
  if (folder) return { ...a, items: inFolder(items, folder, (was) => [...was, page]) }
  return { ...a, items: insert(items, items.findIndex((i) => keyOf(i) === from!.folder) + 1, { page }) }
}

/** One place up or down, past the neighbour the owner sees: those that are not there are passed over. */
export function step<A extends Arrangement>(a: A, key: string, by: -1 | 1, there: (page: string) => boolean): A {
  const move = <T,>(list: T[], at: number, seen: (t: T) => boolean) => {
    let to = at + by
    while (to >= 0 && to < list.length && !seen(list[to])) to += by
    if (to < 0 || to >= list.length) return list
    const next = list.filter((_, i) => i !== at)
    return insert(next, to, list[at])
  }
  if (!has(a.items, key)) return a
  const folder = folderOf(a.items, key)
  if (folder) return { ...a, items: inFolder(a.items, folder.folder, (was) => move(was, was.indexOf(key), there)) }
  return { ...a, items: move(a.items, a.items.findIndex((i) => keyOf(i) === key), (i) => isFolder(i) || there(i.page)) }
}

/** What dropping `from` on `onto` does: into a folder, or beside a page, on the side it comes from. */
export function drop<A extends Arrangement>(a: A, from: string, onto: string | null): A {
  if (from === onto || !has(a.items, from) || onto !== null && !has(a.items, onto)) return a
  const moved = a.items.find((i) => keyOf(i) === from)
  const top = (key: string) => a.items.findIndex((i) => keyOf(i) === (folderOf(a.items, key)?.folder ?? key))
  if (moved && isFolder(moved)) {
    const at = onto === null ? a.items.length : top(onto)
    if (at < 0 || onto !== null && keyOf(a.items[at]) === from) return a
    const down = a.items.indexOf(moved) < at
    const items = a.items.filter((i) => i !== moved)
    return { ...a, items: insert(items, onto === null ? items.length : items.findIndex((i) => i === a.items[at]) + (down ? 1 : 0), moved) }
  }
  if (onto === null) return { ...a, items: [...without(a.items, from), { page: from }] }
  if (a.items.some((i) => isFolder(i) && i.folder === onto)) return put(a, from, onto)
  const into = folderOf(a.items, onto)
  const list = into ? into.pages : a.items.map(keyOf)
  const down = list.includes(from) && list.indexOf(from) < list.indexOf(onto)
  const items = without(a.items, from)
  if (into) return { ...a, items: inFolder(items, into.folder, (was) => insert(was, was.indexOf(onto) + (down ? 1 : 0), from)) }
  return { ...a, items: insert(items, items.findIndex((i) => keyOf(i) === onto) + (down ? 1 : 0), { page: from }) }
}

export const createFolder = <A extends Arrangement>(a: A, folder: string, name: string): A => ({ ...a, items: [...a.items, { folder, name, pages: [] }] })
export const renameFolder = <A extends Arrangement>(a: A, id: string, name: string): A => ({ ...a, items: a.items.map((i) => (isFolder(i) && i.folder === id ? { ...i, name } : i)) })
/** The folder's pages come back out, just after it. */
export const emptyFolder = <A extends Arrangement>(a: A, id: string): A => ({
  ...a, items: a.items.flatMap((i): Item[] => (isFolder(i) && i.folder === id ? [{ ...i, pages: [] }, ...i.pages.map((page) => ({ page }))] : [i])),
})
/** A deleted folder gives its pages back where it stood: no page is ever deleted. */
export const removeFolder = <A extends Arrangement>(a: A, id: string): A => ({ ...a, items: emptyFolder(a, id).items.filter((i) => keyOf(i) !== id) })
