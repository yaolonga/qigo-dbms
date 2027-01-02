import { demoReport } from './monitor'
import { demoTopology, redisSlot } from './redis'
import type { Prepared } from './select'
import { sqlAction } from './demoCodec'
import { mongoDatabases, mongoDemo } from './mongoDemo'
import initSqlJs, { type Database, type SqlValue, type Statement } from 'sql.js'
import wasm from 'sql.js/dist/sql-wasm.wasm?url'
import {
  dbKey,
  initialDb,
  type Request,
  type Relation,
  type Grid,
  type Profile,
  type Structure,
} from './model'

const engine = initSqlJs({ locateFile: () => wasm })
const databases = new Map<string, Database>()
type DemoRedisEntry = { kind: string; value: string; ttl_ms: number }
const redisEntries = new Map<string, Map<string, DemoRedisEntry>>()
function redisData(profileId: string, database: string) {
  const key = JSON.stringify([profileId, database])
  let entries = redisEntries.get(key)
  if (!entries) {
    entries = new Map([
      ['session:demo', { kind: 'string', value: '用户登录状态', ttl_ms: 86_400_000 }],
      ['cart:1001', { kind: 'hash', value: 'sku-1 = 2\nsku-2 = 1', ttl_ms: -1 }],
      ['queue:emails', { kind: 'list', value: '欢迎邮件\n订单通知\n发票提醒', ttl_ms: 3_600_000 }],
      ['tags:featured', { kind: 'set', value: 'redis\ndbms\nqigo', ttl_ms: -1 }],
      ['scores', { kind: 'zset', value: 'alice = 98\nbob = 91', ttl_ms: -1 }],
      ['events', { kind: 'stream', value: '[1-0, action, login]\n[2-0, action, browse]', ttl_ms: -1 }],
    ])
    if (profileId === 'cache-cluster')
      for (let i = 0; i < 60; i++)
        entries.set('user:{' + i + '}:name', { kind: 'string', value: '用户 ' + i, ttl_ms: -1 })
    redisEntries.set(key, entries)
  }
  return entries
}
const quote = (s: string) => '"' + s.replaceAll('"', '""') + '"'

function seed(db: Database) {
  db.run(`
    CREATE TABLE customers(id INTEGER PRIMARY KEY,name TEXT NOT NULL,city TEXT,email TEXT);
    CREATE TABLE products(id INTEGER PRIMARY KEY,name TEXT NOT NULL,price DECIMAL(10,2),stock INTEGER,
      category_id INTEGER REFERENCES categories(id));
    CREATE TABLE orders(id INTEGER PRIMARY KEY,customer TEXT NOT NULL,product TEXT NOT NULL,
      amount DECIMAL(10,2) NOT NULL,status TEXT NOT NULL,city TEXT,created_at DATETIME NOT NULL,
      customer_id INTEGER NOT NULL REFERENCES customers(id));
    CREATE INDEX idx_orders_created ON orders(created_at DESC);
    CREATE INDEX idx_orders_status ON orders(status,city);
    CREATE TABLE categories(id INTEGER PRIMARY KEY,name TEXT UNIQUE);
    CREATE TABLE order_items(id INTEGER PRIMARY KEY,order_id INTEGER REFERENCES orders(id),quantity INTEGER,
      product_id INTEGER REFERENCES products(id));
    CREATE TABLE payments(id INTEGER PRIMARY KEY,order_id INTEGER UNIQUE REFERENCES orders(id),amount DECIMAL(10,2),method TEXT);
    CREATE TABLE reviews(id INTEGER PRIMARY KEY,customer TEXT,score INT,content TEXT,
      customer_id INTEGER REFERENCES customers(id),reviewer_id INTEGER REFERENCES users(id));
    CREATE TABLE users(id INTEGER PRIMARY KEY,username TEXT UNIQUE,role TEXT);
    CREATE VIEW completed_orders AS SELECT * FROM orders WHERE status='已完成';
    CREATE VIEW city_sales AS SELECT city,SUM(amount) AS sales FROM orders GROUP BY city;
    INSERT INTO categories(name) VALUES ('电脑办公'),('智能数码'),('影音娱乐');
    INSERT INTO users(username,role) VALUES ('lin','运营'),('chen','财务'),('wang','仓储');
  `)
  const names =
    '林晓雨 陈宇航 王思远 李沐阳 张若曦 刘子涵 周明轩 许安然 沈嘉宁 吴昊 赵一鸣 苏晚晴 何致远 郑佳怡 顾言 陆星河'.split(
      ' ',
    )
  const cities = '上海 北京 杭州 深圳 广州 成都 南京 武汉 苏州 西安 厦门 重庆 宁波 天津 青岛 长沙'.split(' ')
  const products: [string, number][] = [
    ['MacBook Pro 14″', 14999],
    ['AirPods Pro 2', 1899],
    ['机械键盘 K8', 529],
    ['iPad Air 11″', 4799],
    ['小米手环 9', 249],
    ['Sony WH-1000XM5', 2199],
    ['罗技 MX Master 3S', 699],
    ['iPhone 16 Pro', 7999],
    ['Dell 4K 显示器', 3299],
    ['Kindle Paperwhite', 1099],
    ['华为 Watch GT 5', 1488],
    ['Anker 充电器', 169.9],
    ['USB-C 数据线', 59],
    ['蓝牙音箱', 359],
    ['移动固态硬盘 1TB', 629],
    ['富士 X-T5', 11990],
  ]
  const states = [
    '已完成',
    '配送中',
    '已完成',
    '待付款',
    '已完成',
    '已取消',
    '配送中',
    '已完成',
    '待付款',
    '已完成',
    '配送中',
    '已完成',
  ]
  names.forEach((name, i) => {
    db.run('INSERT INTO customers VALUES (?,?,?,?)', [
      i + 1,
      name,
      cities[i],
      'user' + (i + 1) + '@example.com',
    ])
    db.run('INSERT INTO products VALUES (?,?,?,?,?)', [i + 1, ...products[i], 58 + i * 7, (i % 3) + 1])
  })
  const insert = db.prepare('INSERT INTO orders VALUES (?,?,?,?,?,?,?,?)')
  for (let i = 0; i < 137; i++) {
    const [product, amount] = products[i % 16]
    const person = (i + Math.floor(i / 16) * 3) % 16
    const date = new Date(Date.UTC(2026, 11, 29, 16, 48, 32) - i * 968300 - (i % 7) * 89200)
    insert.run([
      10286 - i,
      names[person],
      product,
      amount,
      states[i % states.length],
      cities[person],
      date.toISOString().slice(0, 19).replace('T', ' '),
      person + 1,
    ])
  }
  insert.free()
  db.run(`INSERT INTO order_items(order_id,quantity,product_id) SELECT o.id,1,p.id FROM orders o JOIN products p ON o.product=p.name;
    INSERT INTO payments(order_id,amount,method) SELECT id,amount,'在线支付' FROM orders WHERE status='已完成';
    INSERT INTO reviews(customer,score,content,customer_id,reviewer_id) SELECT customer,5,'使用体验很好',customer_id,id%3+1 FROM orders WHERE status='已完成';`)
}

function describe(db: Database, table: Relation): Structure {
  const columns = db
    .exec('PRAGMA table_xinfo(' + quote(table.name) + ')')[0]
    ?.values.map(([, name, type, required, , pk, hidden]) => ({
      name: String(name),
      dataType: String(type),
      nullable: !required && !pk,
      pk: Number(pk),
      readOnly: !!hidden || String(type).toUpperCase() === 'BLOB',
    }))
  if (!columns) throw Error('表不存在，请刷新连接树')
  const indexes =
    db.exec('PRAGMA index_list(' + quote(table.name) + ')')[0]?.values.map(([, name, unique]) => ({
      name: String(name),
      unique: !!unique,
      definition: db
        .exec('PRAGMA index_info(' + quote(String(name)) + ')')[0]
        .values.map((r) => r[2])
        .join(', '),
    })) ?? []
  return { columns, indexes }
}

// sql.js exposes the bigint option at runtime, but @types/sql.js omits it.
type PreciseStatement = Statement & {
  get(params: null, config: { useBigInt: boolean }): (SqlValue | bigint)[]
}
const asCell = (v: SqlValue | bigint) =>
  v === null ? null : v instanceof Uint8Array ? '[二进制 · ' + v.length + ' 字节]' : String(v)
function query(db: Database, sql: string, params?: string[]): Grid {
  let grid: Grid | undefined
  for (const statement of db.iterateStatements(sql)) {
    if (params) statement.bind(params)
    const columns = statement.getColumnNames()
    grid = { columns, rows: [], truncated: false }
    while (statement.step()) {
      if (grid.rows.length === 1000) {
        grid.truncated = true
        break
      }
      grid.rows.push((statement as PreciseStatement).get(null, { useBigInt: true }).map(asCell))
    }
    if (!columns.length) grid.affected = db.getRowsModified()
  }
  if (!grid) throw Error('请输入 SQL')
  return grid
}

const stoppedSessions = new Map<string, Set<string>>()
async function execute(profile: Profile, database: string, r: Request) {
  if (r.kind === 'monitor' || r.kind === 'stopSession') {
    const scope = dbKey({ id: profile.id, database })
    const stopped = stoppedSessions.get(scope) ?? new Set<string>()
    const snapshot = demoReport(profile, database, stopped)
    if (r.kind === 'monitor') return snapshot
    if (!['mysql', 'postgres'].includes(profile.driver) || !r.target.confirmed)
      throw Error('请先确认危险操作')
    const row = snapshot.sessions.rows.find((row) => row[0] === r.target.row[0] && row[6] === r.target.row[6])
    if (!row?.[0]) throw Error('会话已变化，请刷新')
    stopped.add(row[0])
    stoppedSessions.set(scope, stopped)
    return
  }
  if (profile.driver === 'mongodb') {
    if (r.kind === 'databases') return mongoDatabases(profile.database)
    if (r.kind === 'mongo') return mongoDemo(r.database, r.operation)
    throw Error('MongoDB 演示仅支持只读文档操作')
  }
  const primary = initialDb(profile) || 'main'
  if (profile.driver === 'redis' && r.kind.startsWith('redis')) {
    const topology = demoTopology(profile)
    if (r.kind === 'redisTopology') return topology
    const entries = redisData(profile.id, database)
    if (r.kind === 'redisScan') {
      const pattern = r.pattern || '*'
      const escaped = pattern
        .replace(/[.+^${}()|[\]\\]/g, '\\$&')
        .replaceAll('*', '.*')
        .replaceAll('?', '.')
      const matcher = new RegExp('^' + escaped + '$')
      const keys = [...entries.keys()].filter((key) => matcher.test(key))
      const start = Number(r.cursor)
      const rows = keys.slice(start, start + r.count).map((key) => ({ key, ...entries.get(key)! }))
      const cursor = start + rows.length < keys.length ? start + rows.length : 0
      return {
        cursor,
        keys: rows.map(({ key, kind, ttl_ms }) => {
          const slot = redisSlot(key)
          const node =
            topology.nodes.find((n) => n.slots.some(([a, b]) => a <= slot && slot <= b)) ?? topology.nodes[0]
          return { key, kind, ttl_ms, node: node.address }
        }),
      }
    }
    if (r.kind === 'redisGetKey') {
      const entry = entries.get(r.key)
      if (!entry) throw Error('Redis 键不存在')
      const lines = entry.value.split('\n')
      const offset = Number(r.cursor)
      const values =
        entry.kind === 'string'
          ? [entry.value.slice(offset, offset + 64 * 1024)]
          : lines.slice(offset, offset + r.limit)
      const next =
        entry.kind === 'string'
          ? offset + values[0].length < entry.value.length
            ? offset + values[0].length
            : 0
          : offset + values.length < lines.length
            ? offset + values.length
            : 0
      return {
        key: r.key,
        kind: entry.kind,
        ttl_ms: entry.ttl_ms,
        value: values.join('\n'),
        cursor: next,
        truncated: next !== 0,
      }
    }
    if (r.kind === 'redisDeleteKey') {
      entries.delete(r.key)
      return undefined
    }
    if (r.kind === 'redisExpireKey') {
      const entry = entries.get(r.key)
      if (!entry) throw Error('Redis 键不存在')
      if (!r.ttl_seconds) {
        entries.delete(r.key)
        return
      }
      entry.ttl_ms = r.ttl_seconds === -1 ? -1 : r.ttl_seconds * 1000
      return undefined
    }
    if (r.kind === 'redisCommand') {
      const command = r.command.trim().split(/\s+/)
      const name = command[0]?.toUpperCase()
      if (
        [
          'FLUSHALL',
          'FLUSHDB',
          'SHUTDOWN',
          'CONFIG',
          'KEYS',
          'EVAL',
          'SELECT',
          'SLOWLOG',
          'CLUSTER',
          'SENTINEL',
          'DEBUG',
          'ACL',
          'CLIENT',
          'MONITOR',
          'SCRIPT',
        ].includes(name)
      )
        throw Error('危险 Redis 命令已拦截')
      if (name === 'PING') return { output: 'PONG', truncated: false }
      if (name === 'DBSIZE') return { output: String(entries.size), truncated: false }
      if (name === 'GET' && command[1])
        return { output: entries.get(command[1])?.value ?? '(nil)', truncated: false }
      return { output: '演示模式未实现该命令', truncated: false }
    }
  }
  if (r.kind === 'databases')
    return profile.id === 'shop' && profile.driver !== 'sqlite'
      ? [...new Set([primary, 'report_db', 'test_db'])]
      : [primary]
  const SQL = await engine
  const key = dbKey({ id: profile.id, database: database || primary })
  if (!databases.has(key)) {
    const db = new SQL.Database()
    if (!database || database === primary) seed(db)
    else if (database === 'report_db') {
      seed(db)
      // The comparison sandbox is intentionally one release behind shop_db.
      db.run(`
        DELETE FROM order_items WHERE order_id >= 10283;
        DELETE FROM payments WHERE order_id >= 10283;
        DELETE FROM orders WHERE id >= 10283;
        UPDATE orders SET status='待核对' WHERE id BETWEEN 10278 AND 10280;
        INSERT INTO orders SELECT id+5000,customer,product,amount,status,city,created_at,customer_id
          FROM orders WHERE id IN (10281,10282);
        DROP INDEX idx_orders_status;
        CREATE INDEX idx_orders_status ON orders(city);
        DROP INDEX idx_orders_created;
        DROP TABLE reviews;
        ALTER TABLE customers DROP COLUMN email;
        ALTER TABLE customers ADD COLUMN legacy_tag TEXT DEFAULT '旧版';
        CREATE TEMP TABLE previous_products AS SELECT * FROM products;
        DROP TABLE products;
        CREATE TABLE products(id INTEGER PRIMARY KEY,name TEXT,price DECIMAL(8,2) DEFAULT 0, stock INTEGER,category_id INTEGER);
        INSERT INTO products SELECT * FROM previous_products;
        DROP TABLE previous_products;
        CREATE TABLE daily_stats(day DATE PRIMARY KEY, orders INTEGER);
        INSERT INTO daily_stats VALUES ('2026-12-29',135);
        CREATE TABLE notes(label TEXT);
        INSERT INTO notes VALUES ('待核对'),('待核对');
      `)
    } else
      db.run(
        "CREATE TABLE notes(label TEXT); INSERT INTO notes VALUES ('待核对'); CREATE TABLE daily_stats(day DATE PRIMARY KEY, orders INTEGER); INSERT INTO daily_stats VALUES ('2026-12-29',137)",
      )
    databases.set(key, db)
  }
  const db = databases.get(key)!
  if (r.kind === 'previewSelect' || r.kind === 'runSelect') {
    const prepared: Prepared = JSON.parse(await sqlAction('select', [profile.driver, r.plan]))
    return r.kind === 'previewSelect' ? prepared : query(db, prepared.sql, prepared.params)
  }
  if (r.kind === 'foreignKeys') return query(db, await sqlAction('foreignKeys', r.offset))
  if (r.kind === 'query') return query(db, r.sql)
  if (r.kind === 'tables')
    return (
      db
        .exec(
          "SELECT name,type FROM sqlite_schema WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*' ORDER BY name",
        )[0]
        ?.values.map(([name, kind]) => ({ name: String(name), schema: '', view: kind === 'view' })) ?? []
    )
  if (r.kind !== 'describe' && r.kind !== 'browse' && r.kind !== 'update') {
    throw Error('演示模式不支持该请求')
  }
  const structure = describe(db, r.table)
  if (r.kind === 'describe') return structure
  const keys = structure.columns.filter((c) => c.pk).sort((a, b) => a.pk - b.pk)
  const name = quote(r.table.name)
  if (r.kind === 'browse') {
    const order = keys.length ? ' ORDER BY ' + keys.map((c) => quote(c.name)).join(', ') : ''
    const grid = query(
      db,
      'SELECT * FROM ' + name + order + ' LIMIT ' + r.size + ' OFFSET ' + (r.page - 1) * r.size,
    )
    return { ...grid, structure, total: Number(db.exec('SELECT COUNT(*) FROM ' + name)[0].values[0][0]) }
  }
  const { edit } = r
  const col = structure.columns.find((c) => c.name === edit.column)
  if (
    !col ||
    col.readOnly ||
    col.pk ||
    r.table.view ||
    !keys.length ||
    keys.some((k) => k.readOnly || edit.keys[k.name] == null)
  )
    throw Error('无法编辑该单元格')
  db.run('BEGIN')
  try {
    db.run(
      'UPDATE ' +
        name +
        ' SET ' +
        quote(col.name) +
        ' = ? WHERE ' +
        keys.map((k) => quote(k.name) + ' = ?').join(' AND '),
      [edit.value, ...keys.map((k) => edit.keys[k.name])],
    )
    if (db.getRowsModified() !== 1) throw Error('记录已变化，请刷新后重试')
    db.run('COMMIT')
  } catch (e) {
    db.run('ROLLBACK')
    throw e
  }
}

self.onmessage = async ({ data }) => {
  if (data.remove) {
    for (const [key, db] of databases)
      if (JSON.parse(key)[0] === data.remove) {
        db.close()
        databases.delete(key)
      }
    for (const key of stoppedSessions.keys())
      if (JSON.parse(key)[0] === data.remove) stoppedSessions.delete(key)
    for (const key of redisEntries.keys()) if (JSON.parse(key)[0] === data.remove) redisEntries.delete(key)
    return
  }
  const { seq, profile, database, request } = data
  try {
    self.postMessage({ seq, value: await execute(profile, database, request) })
  } catch (e) {
    self.postMessage({ seq, error: String(e) })
  }
}
