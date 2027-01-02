import { Channel, invoke } from '@tauri-apps/api/core'
import { demo, request } from './api'
import type { Cell, Driver, Relation, Scope } from './model'
import { runCodec, type Preview, type Progress } from './transfer'

export type Side = Scope & { driver: Driver }
export type Difference = {
  kind: '新增' | '变更' | '删除'
  object: string
  table: string
  name: string
  before: string
  after: string
  group: number
  steps: [number, string][]
  warning: string
  risky: boolean
}
export type Comparison = { differences: Difference[]; notes: string[] }
export type Sample = {
  kind: '新增' | '更新' | '删除'
  before: Cell[] | null
  after: Cell[] | null
  sql: string
  params: Cell[]
}
export type RowDiff = {
  columns: string[]
  keys: string[]
  inserts: number
  updates: number
  deletes: number
  version: string
  samples: Sample[]
}
export type Report = { message: string; statements: { sql: string; ok: boolean; message: string }[] }
type Actions = {
  schema: Comparison
  rows: RowDiff
  inspect: Preview
  execute: Report
  apply: Report
}
type Action =
  | { kind: 'schema' }
  | { kind: 'rows'; limit: number }
  | { kind: 'inspect'; sql: string }
  | { kind: 'execute'; sql: string; confirmed: boolean }
  | { kind: 'apply'; limit: number; version: string; delete: boolean; confirmed: boolean }

export function scriptFor(diff: Difference[], groups: Set<number>) {
  const steps = diff.filter((d) => groups.has(d.group)).flatMap((d) => d.steps)
  const schemas = new Set<string>()
  return steps
    .sort(([a], [b]) => a - b)
    .filter(([stage, sql]) => {
      if (stage !== 0) return true
      if (schemas.has(sql)) return false
      schemas.add(sql)
      return true
    })
    .map(([, sql]) => sql + ';')
    .join('\n\n')
}

async function codec<T>(action: string, data: unknown): Promise<T> {
  const output = await runCodec(action, new TextEncoder().encode(JSON.stringify(data)).buffer)
  return JSON.parse(new TextDecoder().decode(output))
}

const relation = (side: Side, table: Relation) => ({
  ...table,
  schema: side.driver === 'postgres' ? 'public' : '',
})

// Demo catalogs come from the same in-memory databases used by the grid.
// Translate the SQLite PRAGMAs to the profile's display dialect for preview.
async function demoCatalog(side: Side) {
  const tables = (await request(side, { kind: 'tables' })).filter((t) => !t.view)
  if (tables.length > 2000) throw Error('单库对比最多 2000 张表')
  const q = side.driver === 'mysql' ? '`' : '"'
  const quote = (s: string) => q + s.replaceAll(q, q + q) + q
  const query = async (sql: string) => {
    const grid = await request(side, { kind: 'query', sql })
    if (grid.truncated) throw Error('演示目录超过 1,000 行')
    return grid.rows
  }
  const defs = []
  for (const t of tables) {
    const table = relation(side, t)
    const { columns, indexes } = await request(side, { kind: 'describe', table: t })
    const name = "'" + t.name.replaceAll("'", "''") + "'"
    const defaults = await query(
      'SELECT name,dflt_value FROM pragma_table_xinfo(' + name + ') WHERE dflt_value IS NOT NULL',
    )
    const fk = await query('PRAGMA foreign_key_list(' + name + ')')
    const parents = fk.map((r) => r[2]!)
    const foreign = [...new Set(fk.map((r) => r[0]))].map((key) => {
      const parts = fk.filter((r) => r[0] === key)
      const cols = (i: number) => parts.map((r) => quote(r[i]!)).join(', ')
      const first = parts[0]
      const label = 'fk_' + table.name + '_' + first[3]
      const definition =
        'FOREIGN KEY (' +
        cols(3) +
        ') REFERENCES ' +
        quote(first[2]!) +
        (first[4] ? ' (' + cols(4) + ')' : '') +
        ' ON UPDATE ' +
        first[5] +
        ' ON DELETE ' +
        first[6]
      return [label, { definition, constraint: true }]
    })
    const raw = await query(
      'SELECT name,sql FROM sqlite_schema WHERE tbl_name=' +
        name +
        " AND sql IS NOT NULL AND type IN ('table','index') ORDER BY type='table' DESC",
    )
    const native = side.driver === 'sqlite'
    const idx = indexes
      .filter((i) => !i.name.startsWith('sqlite_autoindex_'))
      .map((i) => {
        const sql = raw.find((r) => r[0] === i.name)?.[1]
        const definition =
          native && sql
            ? sql
            : 'CREATE ' +
              (i.unique ? 'UNIQUE ' : '') +
              'INDEX ' +
              quote(i.name) +
              ' ON ' +
              quote(t.name) +
              ' (' +
              i.definition.split(', ').map(quote).join(', ') +
              ')'
        return [i.name, { definition }]
      })
    defs.push({
      table,
      columns,
      defaults: Object.fromEntries(defaults),
      indexes: Object.fromEntries(idx),
      foreign: Object.fromEntries(foreign),
      parents,
      primaryName: t.name + '_pkey',
      create: native ? raw[0][1] : '',
      after: native ? raw.slice(1).map((r) => [1, r[1]]) : [],
    })
  }
  return defs
}

async function demoRows(side: Side) {
  const page = await request(side, { kind: 'browse', table: side.table!, page: 1, size: 1000 })
  if (page.truncated || (page.total ?? 0) > page.rows.length) throw Error('演示模式全量比对上限为 1,000 行')
  return { columns: page.structure!.columns, rows: page.rows }
}

export async function synchronize<A extends Action>(
  source: Side,
  target: Side,
  action: A,
  update: (p: Progress) => void,
): Promise<Actions[A['kind']]>
export async function synchronize(
  source: Side,
  target: Side,
  action: Action,
  update: (p: Progress) => void,
): Promise<Actions[keyof Actions]> {
  if (!demo) {
    const progress = new Channel<Progress>()
    progress.onmessage = update
    return invoke('synchronize', { source, target, action, progress })
  }
  if (action.kind === 'schema')
    return codec('syncSchema', [
      source.driver,
      target.driver,
      await demoCatalog(source),
      await demoCatalog(target),
    ])
  if (action.kind === 'rows')
    return codec('syncRows', [
      target.driver,
      relation(target, target.table!),
      await demoRows(source),
      await demoRows(target),
      action.limit,
    ])
  if (action.kind === 'apply') {
    if (!action.confirmed) throw Error('请先确认写入')
    const diff: RowDiff = await synchronize(source, target, { kind: 'rows', limit: action.limit }, update)
    if (!diff.keys.length || diff.version !== action.version) throw Error('数据已变化或缺少主键，请重新比对')
    const removed = action.delete ? diff.deletes : 0
    return {
      message:
        '模拟完成 · 新增 ' +
        diff.inserts +
        ' · 更新 ' +
        diff.updates +
        ' · 删除 ' +
        removed +
        ' · 未写入演示库',
      statements: [],
    }
  }
  const [check, parts] = await codec<[Preview, string[]]>('syncScript', [target.driver, action.sql])
  if (action.kind === 'inspect') return check
  if (!action.confirmed) throw Error('请先确认脚本')
  return {
    message: '模拟完成 · 未执行 SQL，未写入演示库',
    statements: parts.map((sql) => ({ sql, ok: true, message: '模拟成功' })),
  }
}
