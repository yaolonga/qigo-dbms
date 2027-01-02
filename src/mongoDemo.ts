import { isDocument } from './mongo.ts'
import type { JsonDoc, MongoIndex, MongoOperation, MongoPage, MongoStats } from './model.ts'

const cities = ['杭州', '广州', '北京', '成都', '南京']
const states = ['已完成', '配送中', '待付款']
const id = (i: number) => ({ $oid: (i + 1).toString(16).padStart(24, '0') })
const date = (i: number) => ({ $date: new Date(Date.UTC(2026, 11, 30) - i * 3600000).toISOString() })
const orders = Array.from({ length: 137 }, (_, i) => ({
  _id: id(i),
  order_no: 10001 + i,
  amount: 59 + ((i * 173) % 1200),
  status: states[i % 3],
  customer: { name: ['李明', '陈雨', '苏宁', '王青'][i % 4], city: cities[i % 5] },
  items: [
    { name: '键盘', qty: 1 },
    { name: '数据线', qty: (i % 3) + 1 },
  ],
  created_at: date(i),
}))
const customers = Array.from({ length: 24 }, (_, i) => ({
  _id: id(i),
  city: cities[i % 5],
  points: 200 + i * 3,
  tags: ['会员', '到店'],
}))
const events = Array.from({ length: 62 }, (_, i) => ({
  _id: id(i),
  action: i % 2 ? '浏览' : '下单',
  created_at: date(i),
  source: { client: 'Web', city: cities[i % 5] },
}))
const sets = { orders, customers, events }
type Collection = keyof typeof sets

export function mongoDatabases(primary: string) {
  return [...new Set([primary || 'shop', 'shop', 'analytics'])]
}

function indexes(name: Collection): MongoIndex[] {
  const base = { unique: false, sparse: false, ttl_seconds: null }
  const extra = {
    orders: [
      { ...base, name: 'order_no_1', keys: { order_no: 1 }, unique: true },
      { ...base, name: 'status_time', keys: { status: 1, created_at: -1 } },
    ],
    customers: [{ ...base, name: 'city_1', keys: { city: 1 }, sparse: true }],
    events: [{ ...base, name: 'event_expiry', keys: { created_at: 1 }, ttl_seconds: 86400 }],
  }
  return [{ ...base, name: '_id_', keys: { _id: 1 }, unique: true }, ...extra[name]]
}
function stats(name: Collection): MongoStats {
  const rows = sets[name]
  const size = new TextEncoder().encode(JSON.stringify(rows)).length
  const count = indexes(name).length
  return {
    name,
    count: rows.length,
    size,
    storage: Math.ceil(size / 4096) * 4096,
    index_size: count * 4096,
    indexes: count,
  }
}

function field(row: JsonDoc, path: string): unknown {
  return path
    .split('.')
    .reduce<unknown>((v, k) => (isDocument(v) && Object.hasOwn(v, k) ? v[k] : undefined), row)
}
function compare(a: unknown, b: unknown) {
  if (typeof a === 'number' && typeof b === 'number') return a - b
  const left = JSON.stringify(a) ?? ''
  const right = JSON.stringify(b) ?? ''
  return left < right ? -1 : left > right ? 1 : 0
}
function matches(row: JsonDoc, filter: JsonDoc): boolean {
  return Object.entries(filter).every(([key, expected]) => {
    if ((key === '$and' || key === '$or') && Array.isArray(expected) && expected.every(isDocument)) {
      return key === '$and' ? expected.every((f) => matches(row, f)) : expected.some((f) => matches(row, f))
    }
    if (key.startsWith('$')) throw Error('演示模式暂不支持该逻辑操作符')
    const actual = field(row, key)
    if (
      !isDocument(expected) ||
      !Object.keys(expected).some((k) => k.startsWith('$') && k !== '$oid' && k !== '$date')
    ) {
      return compare(actual, expected) === 0
    }
    return Object.entries(expected).every(([op, v]) => {
      const cmp = compare(actual, v)
      switch (op) {
        case '$gt':
          return actual !== undefined && cmp > 0
        case '$gte':
          return actual !== undefined && cmp >= 0
        case '$lt':
          return actual !== undefined && cmp < 0
        case '$lte':
          return actual !== undefined && cmp <= 0
        case '$eq':
          return cmp === 0
        case '$ne':
          return cmp !== 0
        case '$in':
          return Array.isArray(v) && v.some((item) => compare(actual, item) === 0)
        case '$exists':
          return (actual !== undefined) === v
        default:
          throw Error('演示模式暂不支持该过滤操作符')
      }
    })
  })
}
function sorted(rows: JsonDoc[], sort: JsonDoc) {
  const fields = Object.entries(sort)
  if (fields.some(([, v]) => v !== 1 && v !== -1)) throw Error('排序方向只能是 1 或 -1')
  if (!fields.length) return rows
  return [...rows].sort((a, b) => {
    for (const [k, dir] of fields) {
      const result = compare(field(a, k), field(b, k))
      if (result) return result * Number(dir)
    }
    return 0
  })
}
function project(rows: JsonDoc[], projection: JsonDoc) {
  const entries = Object.entries(projection)
  if (!entries.length) return rows
  if (entries.some(([k, v]) => k.includes('.') || (v !== 0 && v !== 1)))
    throw Error('演示模式仅支持顶层字段的 0、1 投影')
  const flags = entries.filter(([k]) => k !== '_id').map(([, v]) => v)
  if (new Set(flags).size > 1) throw Error('除 _id 外，投影不能混合包含和排除')
  const include = (flags[0] ?? projection._id) === 1
  return rows.map((row) =>
    Object.fromEntries(
      Object.entries(row).filter(([k]) =>
        k === '_id' ? projection[k] !== 0 : include ? projection[k] === 1 : projection[k] !== 0,
      ),
    ),
  )
}
const expression = (row: JsonDoc, v: unknown) =>
  typeof v === 'string' && v.startsWith('$') ? field(row, v.slice(1)) : v
function group(rows: JsonDoc[], spec: JsonDoc) {
  if (!Object.hasOwn(spec, '_id')) throw Error('分组需要 _id')
  const groups = new Map<string, JsonDoc>()
  for (const row of rows) {
    const _id = expression(row, spec._id) ?? null
    const key = JSON.stringify(_id)
    const item: JsonDoc = groups.get(key) ?? { _id }
    for (const [k, acc] of Object.entries(spec)) {
      if (k === '_id') continue
      if (!isDocument(acc) || !Object.hasOwn(acc, '$sum') || k === '__proto__')
        throw Error('演示分组仅支持 $sum')
      const value = expression(row, acc.$sum)
      item[k] = (Object.hasOwn(item, k) ? Number(item[k]) : 0) + (typeof value === 'number' ? value : 0)
    }
    groups.set(key, item)
  }
  return [...groups.values()]
}
function stage(rows: JsonDoc[], step: JsonDoc): JsonDoc[] {
  const [op, arg] = Object.entries(step)[0]
  if (op === '$skip' && typeof arg === 'number' && Number.isInteger(arg) && arg >= 0) return rows.slice(arg)
  if (op === '$limit' && typeof arg === 'number' && Number.isInteger(arg) && arg > 0)
    return rows.slice(0, arg)
  if (op === '$count' && typeof arg === 'string' && arg) return rows.length ? [{ [arg]: rows.length }] : []
  if (isDocument(arg)) {
    if (op === '$match') return rows.filter((row) => matches(row, arg))
    if (op === '$project') return project(rows, arg)
    if (op === '$sort') return sorted(rows, arg)
    if (op === '$group') return group(rows, arg)
  }
  throw Error('演示模式仅支持 $match、$sort、$project、$group、$count、$skip、$limit，请检查参数')
}
export function mongoDemo(
  database: string,
  op: MongoOperation,
): MongoPage | MongoStats[] | MongoIndex[] | MongoStats {
  const available: Collection[] = database === 'analytics' ? ['events'] : ['orders', 'customers']
  if (op.action === 'collections') return available.map(stats)
  const name = available.find((k) => k === op.collection)
  if (!name) throw Error('集合不存在')
  if (op.action === 'stats') return stats(name)
  if (op.action === 'indexes') return indexes(name)
  if (op.action !== 'find' && op.action !== 'aggregate') throw Error('MongoDB 演示仅支持只读操作')
  const source: JsonDoc[] = sets[name]
  const rows =
    op.action === 'find'
      ? project(
          sorted(
            source.filter((row) => matches(row, op.filter)),
            op.sort,
          ),
          op.projection,
        )
      : op.pipeline.reduce(stage, source)
  const end = op.skip + op.limit
  return {
    documents: rows.slice(op.skip, end).map((value) => ({ value, truncated: false })),
    has_more: end < rows.length,
  }
}
