import type { Relation } from './model'
import { tableId, type Link } from './relations.ts'

export type Field = { table: number; name: string }
export type Projection = { field: Field; aggregate?: 'COUNT' | 'AVG' | 'SUM' | 'MIN' | 'MAX' }
export type JoinPair = { source: Field; column: string }
export type Join = { table: Relation; left: boolean; on: JoinPair[] }
export const operators = {
  eq: '=',
  ne: '<>',
  gt: '>',
  ge: '>=',
  lt: '<',
  le: '<=',
  like: 'LIKE',
  notLike: 'NOT LIKE',
  isNull: 'IS NULL',
  notNull: 'IS NOT NULL',
}
export type Rule = { field: Field; op: keyof typeof operators; value: string }
export type Group = { any: boolean; rules: Rule[] }
export type Order = { field: Field; desc: boolean }
export type SelectPlan = {
  from: Relation
  columns: Projection[]
  joins: Join[]
  groups: Group[]
  any: boolean
  order: Order[]
  limit: number
}
export type Prepared = { sql: string; params: string[] }
export type Binding = { plan: SelectPlan; preview: Prepared }

export function joinOptions(tables: Relation[], sources: Relation[], links: Link[]) {
  const catalog = new Map(tables.map((t) => [tableId(t), t]))
  const options: Join[] = []
  sources.forEach((source, i) => {
    const id = tableId(source)
    for (const link of links) {
      const forward = link.from === id
      if (!forward && link.to !== id) continue
      const table = catalog.get(forward ? link.to : link.from)
      if (!table) continue
      const on = link.pairs.map((p) => ({
        source: { table: i, name: forward ? p.from : p.to },
        column: forward ? p.to : p.from,
      }))
      options.push({ table, left: false, on })
    }
  })
  return options
}

// Cut the dependent suffix as well. Earlier conditions cannot refer to it.
export function removeJoin(plan: SelectPlan, index: number): SelectPlan {
  const keep = (r: { field: Field }) => r.field.table <= index
  return {
    ...plan,
    joins: plan.joins.slice(0, index),
    columns: plan.columns.filter(keep),
    order: plan.order.filter(keep),
    groups: plan.groups.map((g) => ({ ...g, rules: g.rules.filter(keep) })).filter((g) => g.rules.length),
  }
}
