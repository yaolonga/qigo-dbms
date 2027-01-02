import type { Cell, Column, Relation } from './model'

export type Pair = { from: string; to: string }
export type Link = { from: string; to: string; pairs: Pair[]; unique?: boolean; inferred?: boolean }
export type Columns = Map<string, Column[]>
export const tableId = ({ schema, name }: Pick<Relation, 'schema' | 'name'>) => JSON.stringify([schema, name])

// Key by constraint, not by table pair (billing and shipping can both reference addresses).
export function appendKeys(keys: Map<string, Link>, rows: Cell[][]) {
  for (const row of rows) {
    if (row.length !== 8 || row.some((v) => v == null)) throw Error('外键目录字段不完整')
    const [schema, name, id, col, refSchema, refName, refCol, unique] = row as string[]
    const key = JSON.stringify([schema, name, id, refSchema, refName])
    const link = keys.get(key) ?? {
      from: tableId({ schema, name }),
      to: tableId({ schema: refSchema, name: refName }),
      pairs: [] as Pair[],
      unique: unique === '1',
    }
    link.pairs.push({ from: col, to: refCol })
    keys.set(key, link)
  }
}

export function inferKeys(tables: Relation[], columns: Columns, known: Link[]) {
  const taken = new Set(known.flatMap((k) => k.pairs.map((p) => JSON.stringify([k.from, p.from]))))
  const result: Link[] = []
  for (const parent of tables) {
    const to = tableId(parent)
    const keys = columns.get(to)?.filter((c) => c.pk)
    if (keys?.length !== 1) continue
    const pk = keys[0].name
    const match =
      pk.toLowerCase() === 'id' ? parent.name.toLowerCase().replace(/s$/, '') + '_id' : pk.toLowerCase()
    for (const child of tables) {
      if (parent === child || child.schema !== parent.schema) continue
      const from = tableId(child)
      const col = columns.get(from)?.find((c) => !c.pk && c.name.toLowerCase() === match)
      if (col && !taken.has(JSON.stringify([from, col.name])))
        result.push({ from, to, pairs: [{ from: col.name, to: pk }], inferred: true })
    }
  }
  return result
}

export type Point = { x: number; y: number }
export const cardWidth = 248,
  rowHeight = 24,
  headerHeight = 36,
  columnPage = 16
export const cardHeight = (cols: Column[]) =>
  headerHeight +
  10 +
  rowHeight * Math.max(1, Math.min(columnPage, cols.length)) +
  (cols.length > columnPage ? rowHeight : 0)
export const pageSize = 16

// Place parents before their children. Break cycles deterministically and
// wrap tall layers, including the common case of a schema without any keys.
export function layout(tables: Relation[], columns: Columns, links: Link[]) {
  const pending = new Set(tables.map(tableId))
  const layers: string[][] = []
  while (pending.size) {
    const waiting = new Set(links.filter((k) => k.from !== k.to && pending.has(k.to)).map((k) => k.from))
    const ready = [...pending].filter((k) => !waiting.has(k))
    if (!ready.length) ready.push([...pending][0])
    // Align siblings with their parents to reduce crossings between adjacent layers.
    const previous = layers.at(-1)
    if (previous) {
      const rank = (id: string) => {
        const parents = links
          .filter((k) => k.from === id)
          .map((k) => previous.indexOf(k.to))
          .filter((n) => n >= 0)
        return parents.length ? parents.reduce((sum, n) => sum + n, 0) / parents.length : Infinity
      }
      ready.sort((a, b) => rank(a) - rank(b))
    }
    for (const id of ready) pending.delete(id)
    while (ready.length) layers.push(ready.splice(0, 4))
  }
  const height = (id: string) => cardHeight(columns.get(id) ?? []) + 32
  const sizes = layers.map((layer) => layer.reduce((h, id) => h + height(id), 0))
  const max = Math.max(0, ...sizes)
  const positions = new Map<string, Point>()
  layers.forEach((layer, i) => {
    let y = (max - sizes[i]) / 2
    for (const id of layer) {
      positions.set(id, { x: i * (cardWidth + 100), y })
      y += height(id)
    }
  })
  return positions
}
