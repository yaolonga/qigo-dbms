import type { Cell, Grid, Profile } from './model'

export type MonitorReport = {
  metrics: [string, string][]
  queries: string | null
  transactions: string | null
  sessions: Grid
  locks: Grid
  slow: Grid
  source: string
  warnings: string[]
}
export type StopTarget = { row: Cell[]; action: 'cancel' | 'terminate'; confirmed: boolean }
export type Section = 'sessions' | 'locks' | 'slow'
export type Sort = { index: number; desc: boolean }

export function perSecond(current: string | null, previous: string | null | undefined, elapsed: number) {
  if (!current || !previous || !/^\d+$/.test(current) || !/^\d+$/.test(previous) || elapsed <= 0) return '—'
  const delta = BigInt(current) - BigInt(previous)
  return delta < 0n ? '—' : ((Number(delta) * 1000) / elapsed).toFixed(2)
}

const collator = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' })
export function monitorRows(rows: Cell[][], filter: string, sort?: Sort) {
  const search = filter.trim().toLowerCase()
  const result = rows.filter((row) => !search || row.some((v) => v?.toLowerCase().includes(search)))
  if (!sort) return result
  return result.sort((a, b) => {
    const x = a[sort.index] ?? '',
      y = b[sort.index] ?? ''
    const order =
      x && y && Number.isFinite(+x) && Number.isFinite(+y) ? Number(x) - Number(y) : collator.compare(x, y)
    return sort.desc ? -order : order
  })
}

const table = (columns: string[] = [], rows: Cell[][] = []): Grid => ({ columns, rows, truncated: false })
export function demoReport(p: Profile, database: string, stopped: Set<string>): MonitorReport {
  const result: MonitorReport = {
    metrics: [],
    queries: null,
    transactions: null,
    sessions: table(),
    locks: table(),
    slow: table(),
    source: '',
    warnings: [],
  }
  const tick = Math.floor(Date.now() / 1000)
  if (p.driver === 'sqlite') {
    result.metrics = [
      ['SQLite 版本', '3.49.1'],
      ['页数', '1240'],
      ['页大小 (B)', '4096'],
      ['空闲页', '16'],
      ['日志模式', 'wal'],
    ]
    result.warnings = ['SQLite 为嵌入式数据库，无服务器会话列表、锁等待目录或内置慢查询日志。']
  } else if (p.driver === 'redis') {
    const node =
      p.redis?.mode === 'cluster' ? p.redis.nodes[0] : p.redis ? 'cache.demo:6379' : p.host + ':' + p.port
    result.metrics = [
      ['已采集节点', p.redis?.mode === 'cluster' ? '3/3' : '1/1'],
      ['已用内存 (MiB)', '156.24'],
      ['连接数', '89'],
      ['键命中率', '98.65%'],
      ['命令/秒', String(3200 + (tick % 40))],
      ['阻塞客户端', '0'],
    ]
    result.source = 'SLOWLOG GET · 各主节点最近 30 条，仅显示命令名'
    result.slow = table(
      ['耗时 (ms)', '时间 (Unix 秒)', '节点', '日志 ID', '命令'],
      [
        ['125.6', String(tick - 15), node, '875', 'HGETALL'],
        ['54.7', String(tick - 67), node, '874', 'ZRANGE'],
      ],
    )
  } else if (p.driver === 'mongodb') {
    result.metrics = [
      ['连接数', '63'],
      ['活跃连接', '12'],
      ['可用连接', '512'],
      ['常驻内存 (MiB)', '483'],
    ]
    result.queries = String(tick * 36)
    result.sessions = table(
      ['操作 ID', '客户端', '命名空间', '已用秒数', '状态', '操作'],
      [
        ['130', 'cache.demo', database + '.orders', '8', '等待锁', 'update'],
        ['231', 'app.demo', database + '.customers', '3', '执行中', 'query'],
      ],
    )
    result.locks = table(
      ['等待 ID', '命名空间', '操作', '已用秒数'],
      [['130', database + '.orders', 'update', '8']],
    )
  } else {
    const pg = p.driver === 'postgres'
    const db = database || p.database || 'shop_db'
    result.metrics = [
      [pg ? '本库连接数' : '连接数', String(35 - stopped.size)],
      ['累计死锁', '2'],
      ['缓存命中率', '99.15%'],
    ]
    result.queries = String(tick * 126)
    result.transactions = String(tick * 31)
    const sessions = [
      [
        '124',
        'orders_app',
        db,
        String(17 + (tick % 15)),
        '等待锁',
        'UPDATE orders SET status = ? WHERE id = ?',
        'order:1',
      ],
      ['218', 'report', db, '11', '执行中', 'SELECT city, SUM(amount) FROM orders GROUP BY city', 'report:2'],
      ['365', 'orders_app', db, '3', '执行中', 'SELECT * FROM customers WHERE name LIKE ?', 'order:3'],
    ].filter((r) => !stopped.has(r[0]))
    if (stopped.has('218') && sessions[0]?.[0] === '124') sessions[0][4] = '执行中'
    result.sessions = table(['ID', '用户', '数据库', '已用秒数', '状态', 'SQL', '会话标识'], sessions)
    result.locks = table(
      ['等待 ID', '阻塞 ID', '数据库', '表', '锁类型'],
      stopped.has('124') || stopped.has('218') ? [] : [['124', '218', db, 'orders', 'RECORD · X']],
    )
    result.source =
      (pg ? 'pg_stat_statements' : 'performance_schema') + ' · 按平均耗时排名的语句摘要，非逐条日志'
    result.slow = table(
      ['平均耗时 (ms)', '调用次数', '数据库', '总耗时 (ms)', 'SQL 摘要'],
      [
        ['1450.26', '12', db, '17403.12', 'SELECT city, SUM(amount) FROM orders GROUP BY city'],
        ['830.5', '36', db, '29898', 'SELECT * FROM customers WHERE name LIKE ?'],
        ['52.8', '145', db, '7656', 'SELECT status, COUNT(*) FROM orders GROUP BY status'],
      ],
    )
  }
  return result
}
