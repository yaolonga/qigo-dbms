// Node 22.14: node --experimental-strip-types --test --test-concurrency=1 scripts/test-connection-search.mjs
import assert from 'node:assert/strict'
import test from 'node:test'
import { connectionKinds, indexConnections, searchConnections } from '../src/connectionSearch.ts'
import { dbKey } from '../src/model.ts'

const connection = (id, name, driver, host = '') => Object.freeze({ id, name, driver, host })
const profiles = Object.freeze([
  connection('east', '华东 订单 10', 'mysql', 'DB-A.example.invalid'),
  connection('west', '西区 订单', 'postgres', 'db-b.example.invalid'),
  connection('backup', '华东 订单 2', 'mysql', 'archive.example.invalid'),
  connection('local', '离线[1].*%_?', 'sqlite'),
])
const index = indexConnections(profiles)
const ids = (result) => result.rows.map(({ profile }) => profile.id)
const find = (keyword, kind = 'all') => searchConnections(index, { keyword, kind })

test('空清单的全部和十一种数据库计数均为零', () => {
  const empty = indexConnections([])
  const counts = {
    all: 0,
    mysql: 0,
    postgres: 0,
    sqlite: 0,
    redis: 0,
    mongodb: 0,
    dm: 0,
    kingbasees: 0,
    opengauss: 0,
    gaussdb: 0,
    oceanbase: 0,
    tidb: 0,
  }
  assert.deepEqual(searchConnections(empty), { rows: [], counts })
  assert.deepEqual(searchConnections(empty, { keyword: '订单', kind: 'dm' }), { rows: [], counts })
})

test('忽略空白和大小写，多关键词可分别命中名称、主机与种类，顺序不限', () => {
  assert.deepEqual(ids(find(' \t\n　')), ids(searchConnections(index)))
  assert.deepEqual(ids(find('  mYsQL　华东\t  db-A\n订单  ')), ['east'])
  assert.deepEqual(ids(find('订单 订单 EXAMPLE 归档')), [])
  assert.deepEqual(ids(find('ARCHIVE 订单 订单')), ['backup'])
  assert.deepEqual(ids(find('PostgreSQL 西区')), ['west'])
  assert.deepEqual(ids(find('离线 sqlite')), ['local'])
})

test('关键词必须在同一个连接内满足，单个词不能跨字段拼接', () => {
  assert.deepEqual(ids(find('华东 db-b')), [])
  assert.deepEqual(ids(find('10db-a')), [])
  assert.deepEqual(ids(find('invalidmysql')), [])
  assert.deepEqual(ids(find('华东 db-a')), ['east'])
})

test('中括号、正则符号和 SQL 通配符都按字面匹配', () => {
  for (const keyword of ['[', '[1]', '.*', '%_?', '离线[1].*%_?']) {
    assert.deepEqual(ids(find(keyword)), ['local'])
  }
  assert.deepEqual(ids(find('订单.*')), [])
})

test('只索引指定连接字段，不搜索内部 ID、用户名、端口和未加载的 SQLite 路径', () => {
  const source = {
    ...connection('hidden-id', '本地', 'sqlite'),
    user: 'sample-user',
    port: 12345,
    database: 'sample-path.db',
  }
  const local = indexConnections([source])
  for (const keyword of ['hidden-id', 'sample-user', '12345', 'sample-path', 'undefined']) {
    assert.deepEqual(ids(searchConnections(local, { keyword })), [])
  }
})

test('种类与搜索取交集，计数取选种类前的关键词结果，零匹配可以还原', () => {
  const result = find('订单', 'mysql')
  assert.deepEqual(ids(result), ['backup', 'east'])
  assert.equal(result.counts.all, 3)
  assert.equal(result.counts.mysql, 2)
  assert.equal(result.counts.postgres, 1)
  assert.equal(result.counts.sqlite, 0)
  assert.deepEqual(ids(find('订单', 'sqlite')), [])
  assert.deepEqual(find('订单', 'sqlite').counts, result.counts)
  assert.equal(find('无匹配', 'mysql').counts.all, 0)
  assert.equal(find('').rows.length, profiles.length)
  assert.equal(result.counts.all, 3)
})

test('国产库按自身种类计数，兼容协议及连接名称不改变归属', () => {
  const sources = connectionKinds.map((driver) => connection(driver, '测试', driver))
  sources.push(connection('plain', '达梦 TiDB', 'mysql'))
  const catalog = indexConnections(sources)
  const { counts } = searchConnections(catalog)
  assert.equal(counts.all, sources.length)
  for (const kind of connectionKinds) {
    const result = searchConnections(catalog, { kind })
    assert.deepEqual(new Set(ids(result)), new Set(kind === 'mysql' ? ['mysql', 'plain'] : [kind]))
    assert.equal(counts[kind], result.rows.length)
    assert.deepEqual(result.counts, counts)
  }
})

test('中文种类、产品名和标识均可检索，兼容库不会误命中协议名', () => {
  const catalog = indexConnections(connectionKinds.map((driver) => connection(driver, '报表', driver)))
  for (const [keyword, kind] of [
    ['达梦 DM8', 'dm'],
    ['金仓 人大 KInGBaseES', 'kingbasees'],
    ['开源高斯 OpenGauss', 'opengauss'],
    ['华为高斯 GaussDB', 'gaussdb'],
    ['OceanBase', 'oceanbase'],
    ['tidb', 'tidb'],
    ['mysql', 'mysql'],
    ['POSTGRES', 'postgres'],
    ['sqlite', 'sqlite'],
  ]) {
    assert.deepEqual(ids(searchConnections(catalog, { keyword: '报表 ' + keyword })), [kind])
  }
  assert.equal(searchConnections(catalog, { keyword: '高斯' }).counts.all, 2)
})

test('名称按数字自然排序，升降序都保留同名顺序、对象身份和原数组', () => {
  const source = Object.freeze([
    connection('ten', '报表10', 'postgres'),
    connection('a', '报表2', 'sqlite'),
    connection('b', '报表2', 'mysql'),
  ])
  const asc = searchConnections(indexConnections(source))
  const desc = searchConnections(indexConnections(source, 'desc'))
  assert.deepEqual(ids(asc), ['a', 'b', 'ten'])
  assert.deepEqual(ids(desc), ['ten', 'a', 'b'])
  assert.strictEqual(asc.rows[0].profile, source[1])
  assert.strictEqual(desc.rows[0].profile, source[0])
  assert.deepEqual(asc.counts, desc.counts)
  assert.deepEqual(
    source.map((p) => p.id),
    ['ten', 'a', 'b'],
  )
})

test('重建索引反映连接更名、换主机、变更驱动和删除', () => {
  const next = indexConnections([connection('east', '新库', 'postgres', 'new.example.invalid')])
  assert.deepEqual(ids(searchConnections(next, { keyword: '新库 new postgres' })), ['east'])
  assert.equal(searchConnections(next, { keyword: 'db-a' }).counts.all, 0)
  assert.equal(searchConnections(next).counts.mysql, 0)
  assert.deepEqual(ids(find('db-a')), ['east'])
})

const sales = dbKey({ id: 'east', database: 'Sales' })
const archive = dbKey({ id: 'east', database: '旧库' })
const orders = Object.freeze({ name: '明细', schema: 'Public', view: false })
const summary = Object.freeze({ name: '汇总', schema: 'Public', view: true })
const catalog = {
  dbs: { east: ['Sales', '旧库', '尚未展开'] },
  tables: {
    [sales]: Object.freeze([orders, summary]),
    [archive]: [{ name: '明细', schema: 'History', view: false }],
  },
  errors: {},
}
const tree = (keyword, kind = 'all') => searchConnections(index, { keyword, kind }, catalog)

test('沿同一路径组合主机、类型、数据库、模式和视图名，只返回命中节点', () => {
  const result = tree('mysql DB-A sales public. 汇总')
  assert.deepEqual(ids(result), ['east'])
  assert.deepEqual(result.rows[0].databases, [{ database: 'Sales', relations: [summary] }])
  assert.strictEqual(result.rows[0].databases[0].relations[0], summary)
  assert.deepEqual(tree('旧库 hiStory 明细').rows[0].databases, [
    { database: '旧库', relations: catalog.tables[archive] },
  ])
})

test('同一连接命中多库、多表只计一次，种类筛选也涵盖下级命中', () => {
  const result = tree('明细')
  assert.equal(result.rows[0].databases.length, 2)
  assert.equal(result.counts.all, 1)
  assert.equal(result.counts.mysql, 1)
  assert.deepEqual(tree('public').rows[0].databases[0].relations, [orders, summary])
  assert.deepEqual(tree('明细', 'postgres'), { rows: [], counts: result.counts })
})

test('不同库或不同表的关键词不能拼凑出命中', () => {
  for (const keyword of ['明细 汇总', 'Sales 旧库', 'Sales History', '旧库 Public', '尚未展开 明细']) {
    assert.deepEqual(ids(tree(keyword)), [])
  }
})

test('连接已命中时跳过目录遍历，库名命中不要求已加载表', () => {
  const noRead = {
    get dbs() {
      assert.fail('不应读取数据库列表')
    },
    errors: {},
  }
  const onlyEast = indexConnections([profiles[0]])
  for (const keyword of ['', '华东 db-a']) {
    const result = searchConnections(onlyEast, { keyword }, noRead)
    assert.equal(result.rows[0].databases, undefined)
  }
  assert.deepEqual(tree('华东 尚未展开').rows[0].databases, [{ database: '尚未展开' }])
})

test('连接或库加载失败不暴露过期子节点，仍可搜索父节点进行重试', () => {
  const failed = (keyword, key) =>
    searchConnections(index, { keyword }, { ...catalog, errors: { [key]: '模拟失败' } })
  assert.deepEqual(ids(failed('明细', 'east')), [])
  assert.deepEqual(ids(failed('db-a', 'east')), ['east'])
  assert.deepEqual(ids(failed('汇总', sales)), [])
  assert.deepEqual(ids(failed('Sales', sales)), ['east'])
  assert.deepEqual(ids(failed('旧库 明细', sales)), ['east'])
})

test('一万条合成连接复用索引，筛选保持准确计数和原始对象', () => {
  const many = Array.from({ length: 10000 }, (_, i) =>
    connection(String(i), '测试' + i, i % 2 ? 'dm' : 'mysql', 'shard-' + (i % 10) + '.example.invalid'),
  )
  const prepared = indexConnections(many)
  const matches = searchConnections(prepared, { keyword: '测试 shard-3 达梦' })
  assert.equal(matches.counts.all, 1000)
  assert.equal(matches.counts.dm, 1000)
  assert.strictEqual(matches.rows[0].profile, many[3])
  assert.strictEqual(matches.rows.at(-1).profile, many[9993])
  assert.equal(searchConnections(prepared, { kind: 'mysql' }).rows.length, 5000)
})
