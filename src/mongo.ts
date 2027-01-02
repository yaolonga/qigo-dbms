import type { JsonDoc, MongoQuery } from './model.ts'

// URI input is transient. Never return the original string or a URL parser error.
export function parseMongoUri(text: string) {
  try {
    const raw = text.trim()
    if (!/^mongodb:\/\//i.test(raw) || /[\s#\\]/.test(raw)) throw Error()
    const url = new URL(raw)
    const host = url.hostname
    const database = decodeURIComponent(url.pathname.replace(/^\//, ''))
    const user = decodeURIComponent(url.username)
    const password = decodeURIComponent(url.password)
    const params = url.searchParams
    const keys = [...params.keys()]
    const tls = params.get('tls') ?? 'false'
    const authSource = params.get('authSource') ?? (database || 'admin')
    const port = Number(url.port || 27017)
    const timeout = params.get('connectTimeoutMS') ?? '8000'
    const timeout_ms = Number(timeout)
    if (
      !host ||
      /[%,@]/.test(host) ||
      !port ||
      (password && !user) ||
      !['true', 'false'].includes(tls) ||
      !/^\d+$/.test(timeout) ||
      timeout_ms < 100 ||
      timeout_ms > 120000 ||
      keys.length !== new Set(keys).size ||
      keys.some((k) => !['authSource', 'tls', 'connectTimeoutMS'].includes(k)) ||
      (url.pathname && url.pathname.slice(1).includes('/')) ||
      !authSource ||
      (database && !validMongoDatabase(database)) ||
      !validMongoDatabase(authSource)
    )
      throw Error()
    return { fields: { host, port, database, user, authSource, tls: tls === 'true', timeout_ms }, password }
  } catch {
    throw Error('MongoDB URI 无效。仅支持单主机及 authSource、tls、connectTimeoutMS 参数。')
  }
}

export const validMongoDatabase = (name: string) =>
  !!name.trim() && new TextEncoder().encode(name).length < 64 && !/[\x00-\x20.\\/"$:*?<>|\x7f]/.test(name)

export function isDocument(value: unknown): value is JsonDoc {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

function checkReadOnly(value: unknown, depth = 0) {
  if (depth > 64) throw Error('JSON 嵌套过深')
  if (
    typeof value === 'number' &&
    (!Number.isFinite(value) || (Number.isInteger(value) && !Number.isSafeInteger(value)))
  ) {
    throw Error('数字超出安全范围，请改用 $numberLong 或 $numberDecimal 扩展 JSON')
  }
  if (!value || typeof value !== 'object') return
  for (const [key, child] of Object.entries(value)) {
    if (/^\$(out|merge|where|function|accumulator|code)$/i.test(key)) {
      throw Error('只读模式已拦截 MongoDB 写入阶段或服务器脚本')
    }
    if (key.includes('\0')) throw Error('字段名不能包含空字符')
    checkReadOnly(child, depth + 1)
  }
}

function parse(text: string, label: string) {
  if (new TextEncoder().encode(text).length > 65536) throw Error(label + '不能超过 64 KiB')
  let value: unknown
  try {
    value = JSON.parse(text)
  } catch {
    throw Error(label + '不是合法的 JSON')
  }
  checkReadOnly(value)
  return value
}

function objectInput(input: string, label: string) {
  const value = parse(input.trim() || '{}', label)
  if (!isDocument(value)) throw Error(label + '必须是 JSON 对象')
  return value
}

export function findQuery(filterText: string, sortText: string, projectionText: string): MongoQuery {
  const filter = objectInput(filterText, '过滤器')
  const sort = objectInput(sortText, '排序')
  if (Object.entries(sort).some(([key, dir]) => !key || (dir !== 1 && dir !== -1)))
    throw Error('排序方向只能是 1 或 -1')
  return { action: 'find', filter, sort, projection: objectInput(projectionText, '投影') }
}

export function aggregateQuery(text: string): MongoQuery {
  const pipeline = parse(text, '聚合管道')
  if (
    !Array.isArray(pipeline) ||
    pipeline.length > 998 ||
    !pipeline.every(
      (stage) => isDocument(stage) && Object.keys(stage).length === 1 && /^\$.+/.test(Object.keys(stage)[0]),
    )
  ) {
    throw Error('管道应为 JSON 数组，每个阶段仅含一个 $ 操作符，最多 998 个阶段')
  }
  return { action: 'aggregate', pipeline }
}

export function bytesText(bytes: number | null) {
  if (bytes == null) return '—'
  const unit = Math.min(4, Math.floor(Math.log2(Math.max(1, bytes)) / 10))
  return (bytes / 1024 ** unit).toFixed(unit ? 1 : 0) + ' ' + ['B', 'KiB', 'MiB', 'GiB', 'TiB'][unit]
}
