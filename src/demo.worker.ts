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
const quote = (s: string) => '"' + s.replaceAll('"', '""') + '"'

function seed(db: Database) {
  db.run(`
    CREATE TABLE customers(id INTEGER PRIMARY KEY,name TEXT NOT NULL,city TEXT,email TEXT);
    CREATE TABLE products(id INTEGER PRIMARY KEY,name TEXT NOT NULL,price DECIMAL(10,2),stock INTEGER);
    CREATE TABLE orders(id INTEGER PRIMARY KEY,customer TEXT NOT NULL,product TEXT NOT NULL,
      amount DECIMAL(10,2) NOT NULL,status TEXT NOT NULL,city TEXT,created_at DATETIME NOT NULL);
    CREATE INDEX idx_orders_created ON orders(created_at DESC);
    CREATE INDEX idx_orders_status ON orders(status,city);
    CREATE TABLE categories(id INTEGER PRIMARY KEY,name TEXT UNIQUE);
    CREATE TABLE order_items(id INTEGER PRIMARY KEY,order_id INTEGER,quantity INTEGER);
    CREATE TABLE payments(id INTEGER PRIMARY KEY,order_id INTEGER,amount DECIMAL(10,2),method TEXT);
    CREATE TABLE reviews(id INTEGER PRIMARY KEY,customer TEXT,score INT,content TEXT);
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
    db.run('INSERT INTO products VALUES (?,?,?,?)', [i + 1, ...products[i], 58 + i * 7])
  })
  const insert = db.prepare('INSERT INTO orders VALUES (?,?,?,?,?,?,?)')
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
    ])
  }
  insert.free()
  db.run(`INSERT INTO order_items(order_id,quantity) SELECT id,1 FROM orders;
    INSERT INTO payments(order_id,amount,method) SELECT id,amount,'在线支付' FROM orders WHERE status='已完成';
    INSERT INTO reviews(customer,score,content) SELECT customer,5,'使用体验很好' FROM orders WHERE status='已完成';`)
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
function query(db: Database, sql: string): Grid {
  let grid: Grid | undefined
  for (const statement of db.iterateStatements(sql)) {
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

async function execute(profile: Profile, database: string, r: Request) {
  const primary = initialDb(profile) || 'main'
  if (r.kind === 'databases')
    return profile.id === 'shop' && profile.driver !== 'sqlite'
      ? [...new Set([primary, 'report_db', 'test_db'])]
      : [primary]
  const SQL = await engine
  const key = dbKey({ id: profile.id, database: database || primary })
  if (!databases.has(key)) {
    const db = new SQL.Database()
    if (!database || database === primary) seed(db)
    else
      db.run(
        "CREATE TABLE daily_stats(day DATE PRIMARY KEY, orders INTEGER); INSERT INTO daily_stats VALUES ('2026-12-29',137)",
      )
    databases.set(key, db)
  }
  const db = databases.get(key)!
  if (r.kind === 'query') return query(db, r.sql)
  if (r.kind === 'tables')
    return (
      db
        .exec(
          "SELECT name,type FROM sqlite_schema WHERE type IN ('table','view') AND name NOT GLOB 'sqlite_*' ORDER BY name",
        )[0]
        ?.values.map(([name, kind]) => ({ name: String(name), schema: '', view: kind === 'view' })) ?? []
    )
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
    return
  }
  const { seq, profile, database, request } = data
  try {
    self.postMessage({ seq, value: await execute(profile, database, request) })
  } catch (e) {
    self.postMessage({ seq, error: String(e) })
  }
}
