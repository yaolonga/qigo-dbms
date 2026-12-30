export const drivers = { mysql: 'MySQL', postgres: 'PostgreSQL', sqlite: 'SQLite' }
export type Driver = keyof typeof drivers
export interface Profile {
  id: string
  name: string
  driver: Driver
  host: string
  user: string
  port: number
  database: string
  tls: boolean
}
export type Target = { id: string; database: string }
export type Relation = { name: string; schema: string; view: boolean }
export type Column = { name: string; dataType: string; nullable: boolean; pk: number; readOnly: boolean }
export type Structure = {
  columns: Column[]
  indexes: { name: string; unique: boolean; definition: string }[]
}
export type Cell = string | null
export type Grid = {
  columns: string[]
  rows: Cell[][]
  total?: number | null
  affected?: number | null
  structure?: Structure | null
  truncated: boolean
}
export type Edit = { column: string; value: Cell; keys: Record<string, string> }
export type Request =
  | { kind: 'databases' }
  | { kind: 'tables' }
  | { kind: 'describe'; table: Relation }
  | { kind: 'browse'; table: Relation; page: number; size: number }
  | { kind: 'update'; table: Relation; edit: Edit }
  | { kind: 'query'; sql: string }
export type Reply = {
  databases: string[]
  tables: Relation[]
  describe: Structure
  browse: Grid
  update: void
  query: Grid
}
export type Scope = Target & { table?: Relation }
export type Tab = Scope & { key: string; title: string; sql: string }
export const titleOf = (t: Relation) => (t.schema ? t.schema + '.' + t.name : t.name)
export const dbKey = (t: Target) => JSON.stringify([t.id, t.database])
export const labelOf = (t: Scope) => JSON.stringify([t.id, t.database, t.table?.schema, t.table?.name])
export const initialDb = (p: Profile) => (p.driver === 'sqlite' ? 'main' : p.database)
export const sampleSql = `-- 查询最近的订单记录
SELECT id, customer, product, amount, status, city, created_at
FROM orders
WHERE amount >= 100
ORDER BY created_at DESC
LIMIT 100;`
export const sampleProfiles: Profile[] = [
  {
    id: 'shop',
    name: '电商主库',
    driver: 'mysql',
    database: 'shop_db',
    host: '127.0.0.1',
    port: 3306,
    user: 'root',
    tls: false,
  },
  {
    id: 'analytics',
    name: '数据分析库',
    driver: 'postgres',
    database: 'analytics',
    host: 'localhost',
    port: 5432,
    user: 'postgres',
    tls: false,
  },
  {
    id: 'local',
    name: '本地开发库',
    driver: 'sqlite',
    database: 'local.db',
    host: '',
    port: 0,
    user: '',
    tls: false,
  },
]
