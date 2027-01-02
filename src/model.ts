import type { MonitorReport, StopTarget } from './monitor'
import type { RedisMode, RedisTopology } from './redis'
import type { Binding, Prepared, SelectPlan } from './select'
export const drivers = {
  mysql: 'MySQL',
  postgres: 'PostgreSQL',
  sqlite: 'SQLite',
  redis: 'Redis',
  mongodb: 'MongoDB',
}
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
  redis?: RedisMode
  db_index: number
  timeout_ms: number
  authSource?: string
}
export type Target = { id: string; database: string }
export type Relation = { name: string; schema: string; view: boolean; stats?: MongoStats }
export type JsonDoc = Record<string, unknown>
export type MongoStats = {
  name: string
  count: number | null
  size: number | null
  storage: number | null
  indexes: number | null
  index_size: number | null
}
export type MongoIndex = {
  name: string
  keys: JsonDoc
  unique: boolean
  sparse: boolean
  ttl_seconds: number | null
}
export type MongoPage = { documents: { value: JsonDoc; truncated: boolean }[]; has_more: boolean }
export type MongoQuery =
  | { action: 'find'; filter: JsonDoc; sort: JsonDoc; projection: JsonDoc }
  | { action: 'aggregate'; pipeline: JsonDoc[] }
export type MongoOperation =
  | { action: 'collections' }
  | { action: 'stats' | 'indexes'; collection: string }
  | (MongoQuery & { collection: string; limit: number; skip: number })
export type MongoReply = {
  collections: MongoStats[]
  stats: MongoStats
  indexes: MongoIndex[]
  find: MongoPage
  aggregate: MongoPage
}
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
  | { kind: 'mongo'; database: string; operation: MongoOperation }
  | { kind: 'tables' }
  | { kind: 'foreignKeys'; offset: number }
  | { kind: 'previewSelect' | 'runSelect'; plan: SelectPlan }
  | { kind: 'describe'; table: Relation }
  | { kind: 'browse'; table: Relation; page: number; size: number }
  | { kind: 'update'; table: Relation; edit: Edit }
  | { kind: 'query'; sql: string }
  | { kind: 'monitor' }
  | { kind: 'stopSession'; target: StopTarget }
  | { kind: 'redisTopology' }
  | { kind: 'redisScan'; cursor: number | string; pattern: string; count: number }
  | { kind: 'redisGetKey'; key: string; cursor: number | string; limit: number }
  | { kind: 'redisDeleteKey'; key: string }
  | { kind: 'redisExpireKey'; key: string; ttl_seconds: number }
  | { kind: 'redisCommand'; command: string }
export type Reply = {
  databases: string[]
  mongo: MongoReply[keyof MongoReply]
  tables: Relation[]
  foreignKeys: Grid
  previewSelect: Prepared
  runSelect: Grid
  describe: Structure
  browse: Grid
  update: void
  query: Grid
  monitor: MonitorReport
  stopSession: void
  redisTopology: RedisTopology
  redisScan: RedisKeyPage
  redisGetKey: RedisValue
  redisDeleteKey: void
  redisExpireKey: void
  redisCommand: RedisReply
}
export type RedisKey = { node: string; key: string; kind: string; ttl_ms: number }
export type RedisKeyPage = { cursor: number | string; keys: RedisKey[] }
export type RedisValue = {
  key: string
  kind: string
  ttl_ms: number
  value: string
  cursor: number | string
  truncated: boolean
}
export type RedisReply = { output: string; truncated: boolean }
export type Scope = Target & { table?: Relation }
export type Tab = Scope & {
  key: string
  title: string
  sql: string
  tool?: 'er' | 'builder' | 'sync' | 'redis' | 'monitor'
  binding?: Binding
}
export const titleOf = (t: Relation) => (t.schema ? t.schema + '.' + t.name : t.name)
export const dbKey = (t: Target) => JSON.stringify([t.id, t.database])
export const labelOf = (t: Scope) => JSON.stringify([t.id, t.database, t.table?.schema, t.table?.name])
export const initialDb = (p: Profile) =>
  p.driver === 'sqlite' ? 'main' : p.driver === 'redis' ? String(p.db_index ?? 0) : p.database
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
    db_index: 0,
    timeout_ms: 0,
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
    db_index: 0,
    timeout_ms: 0,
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
    db_index: 0,
    timeout_ms: 0,
  },
  {
    id: 'cache',
    name: '缓存演示',
    driver: 'redis',
    database: '',
    host: '127.0.0.1',
    port: 6379,
    user: '',
    tls: false,
    db_index: 0,
    timeout_ms: 8000,
  },
  {
    id: 'cache-cluster',
    name: 'Redis 集群演示',
    driver: 'redis',
    redis: { mode: 'cluster', nodes: ['cache.demo:7000', 'cache.demo:7001', 'cache.demo:7002'] },
    database: '',
    host: 'cache.demo',
    port: 7000,
    user: '',
    tls: false,
    db_index: 0,
    timeout_ms: 8000,
  },
  {
    id: 'documents',
    name: '文档演示',
    driver: 'mongodb',
    database: 'shop',
    host: '127.0.0.1',
    port: 27017,
    user: '',
    authSource: 'admin',
    tls: false,
    db_index: 0,
    timeout_ms: 8000,
  },
]
