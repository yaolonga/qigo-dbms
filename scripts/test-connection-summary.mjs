// Node 22.14: node --experimental-strip-types --test --test-concurrency=1 scripts/test-connection-summary.mjs
import assert from 'node:assert/strict'
import test from 'node:test'
import { connectionKinds, indexConnections, searchConnections } from '../src/connectionSearch.ts'
import { intersectSummary, recentConnections, summarizeConnections } from '../src/connectionSummary.ts'
import { dbKey } from '../src/model.ts'

const profile = (id, driver = 'mysql', fields = {}) =>
  Object.freeze({
    id,
    name: '示例' + id,
    driver,
    host: 'demo.example.invalid',
    user: 'demo',
    port: 3306,
    database: '',
    tls: false,
    ...fields,
  })
const ids = (rows) => rows.map(({ profile }) => profile.id)
const emptyMatches = { recent: [], incomplete: [], missingPassword: [], unknownPassword: [] }

test('空清单的总数、十一种数据库、未知种类和全部交集均为空', () => {
  const summary = summarizeConnections([])
  assert.equal(summary.total, 0)
  assert.deepEqual(summary.byKind, {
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
    unknown: 0,
  })
  for (const list of [summary.ids, summary.incomplete, summary.missingPassword, summary.unknownPassword]) {
    assert.equal(list.size, 0)
  }
  const recent = recentConnections(summary.ids, new Set(['old']), 'missing')
  assert.equal(recent.size, 0)
  assert.deepEqual(intersectSummary([], { ...summary, recent }), emptyMatches)
})

test('按驱动标识分别累加十一种数据库，名称和兼容协议不影响归属', () => {
  const profiles = Object.freeze([
    ...connectionKinds.map((kind) => profile(kind, kind, { database: 'demo.db' })),
    profile('a', 'mysql', { name: '达梦 TiDB' }),
    profile('b', 'kingbasees', { name: 'PostgreSQL' }),
  ])
  const summary = summarizeConnections(profiles)
  assert.equal(summary.total, connectionKinds.length + 2)
  for (const kind of connectionKinds) {
    assert.equal(summary.byKind[kind], ['mysql', 'kingbasees'].includes(kind) ? 2 : 1)
  }
  assert.equal(summary.byKind.unknown, 0)
  assert.equal(summary.incomplete.size, 0)
  assert.equal(summary.unknownPassword.size, connectionKinds.length + 1)
  assert.equal(summarizeConnections([]).byKind.mysql, 0)
})

test('未知、空白和对象原型同名的种类统一计入未知，不猜测网络字段', () => {
  const kinds = ['new-db', '', ' ', 'all', 'unknown', '__proto__', 'constructor', 'toString', null]
  const profiles = kinds.map((kind, i) => profile(String(i), kind, { host: '', port: 0, user: '' }))
  const summary = summarizeConnections([...profiles, profile('valid')])
  assert.equal(summary.byKind.unknown, kinds.length)
  assert.equal(summary.byKind.mysql, 1)
  assert.equal(
    Object.values(summary.byKind).reduce((n, count) => n + count),
    summary.total,
  )
  for (const p of profiles) assert.deepEqual(summary.incomplete.get(p.id), ['未知种类'])
  assert.deepEqual([...summary.unknownPassword], ['valid'])
})

test('网络连接默认库可空，按连接合并空白名称、ID、主机、用户名及无效端口', () => {
  const { incomplete } = summarizeConnections([
    profile('ok', 'postgres'),
    profile(' ', 'mysql', { name: '\t', host: '　', user: ' ', port: 0 }),
    profile('dm', 'dm', { user: undefined }),
    profile('a', 'tidb', { host: 'demo.invalid/path' }),
    profile('b', 'oceanbase', { host: 'bad@demo.invalid' }),
  ])
  assert.deepEqual(
    [...incomplete],
    [
      [' ', ['连接 ID', '名称', '主机', '端口', '用户名']],
      ['dm', ['用户名']],
      ['a', ['主机']],
      ['b', ['主机']],
    ],
  )
})

test('网络端口只接受 1 到 65535 的整数', () => {
  const ports = [1, 65535, 0, -1, 65536, 1.5, NaN, Infinity, '3306', undefined]
  const { incomplete } = summarizeConnections(ports.map((port, i) => profile(String(i), 'mysql', { port })))
  assert.equal(incomplete.size, ports.length - 2)
  for (const [i] of ports.entries()) {
    assert.deepEqual(incomplete.get(String(i)), i < 2 ? undefined : ['端口'])
  }
})

test('SQLite 检查文件路径，排除空白、内存库和缺字段，忽略网络项和密码标志', () => {
  const files = ['demo.db', '　', ':memory:', ' :memory: ', undefined]
  const profiles = files.map((database, i) =>
    profile(String(i), 'sqlite', { host: '', user: '', port: 0, database }),
  )
  const summary = summarizeConnections(profiles, new Map([['0', false]]))
  assert.equal(summary.incomplete.size, 4)
  assert.equal(summary.incomplete.has('0'), false)
  for (const issues of summary.incomplete.values()) assert.deepEqual(issues, ['文件路径'])
  assert.equal(summary.unknownPassword.size + summary.missingPassword.size, 0)
})

test('密码仅识别明确的有无标志，未知、未填和信息不全分别计数', () => {
  const profiles = [profile('a'), profile('b'), profile('c'), profile('d', 'dm', { port: 0 })]
  const unknown = summarizeConnections(profiles)
  assert.equal(unknown.missingPassword.size, 0)
  assert.equal(unknown.incomplete.size, 1)
  assert.equal(unknown.unknownPassword.size, 4)
  const status = new Map([
    ['a', true],
    ['b', false],
    ['d', false],
    ['deleted', false],
  ])
  const summary = summarizeConnections(profiles, status)
  assert.deepEqual([...summary.missingPassword], ['b', 'd'])
  assert.deepEqual([...summary.unknownPassword], ['c'])
  assert.deepEqual([...summary.incomplete.keys()], ['d'])
  assert.equal(status.size, 4)
})

test('不读取额外密码属性，汇总只保留 ID、计数和问题名称', () => {
  const p = {
    ...profile('__proto__', 'mysql', { host: '' }),
    get password() {
      assert.fail('不应读取密码字段')
    },
  }
  const summary = summarizeConnections([p])
  assert.deepEqual([...summary.ids], ['__proto__'])
  assert.deepEqual([...summary.incomplete], [['__proto__', ['主机']]])
  assert.deepEqual([...summary.unknownPassword], ['__proto__'])
})

test('最近使用去重并移到首位，忽略不存在的 ID，不修改原清单', () => {
  const { ids } = summarizeConnections([profile('a'), profile('b'), profile('c')])
  const original = new Set(['b', 'a', 'c'])
  const moved = recentConnections(ids, original, 'a')
  assert.deepEqual([...original], ['b', 'a', 'c'])
  assert.deepEqual([...moved], ['a', 'b', 'c'])
  assert.deepEqual([...recentConnections(ids, moved, 'a')], ['a', 'b', 'c'])
  assert.deepEqual([...recentConnections(ids, moved, 'gone')], ['a', 'b', 'c'])
  assert.deepEqual([...recentConnections(ids, new Set())], [])
})

test('同名连接按 ID 区分，更名换种类后复用新行，删除后清理最近记录', () => {
  const recent = new Set(['a', 'gone', 'b'])
  const profiles = [profile('b', 'mysql', { name: '同名' }), profile('a', 'dm', { name: '同名' })]
  const summary = summarizeConnections(profiles)
  const kept = recentConnections(summary.ids, recent)
  assert.deepEqual([...kept], ['a', 'b'])
  const changed = [profile('a', 'tidb', { name: '新名称' }), ...profiles.slice(0, 1), profile('gone')]
  const rows = searchConnections(indexConnections(changed)).rows
  const match = intersectSummary(rows, { ...summarizeConnections(changed), recent: kept })
  assert.deepEqual(ids(match.recent), ['a', 'b'])
  assert.strictEqual(match.recent[0].profile, changed[0])
})

const profiles = Object.freeze([
  profile('a', 'mysql', { name: '东区 2', user: ' ' }),
  profile('b', 'mysql', { name: '东区 10', port: 0 }),
  profile('c', 'postgres', { name: '东区 3', host: '' }),
  profile('d', 'mysql', { name: '西区 4' }),
  profile('e', 'sqlite', { name: '离线', database: 'demo.db' }),
])
const summary = {
  ...summarizeConnections(
    profiles,
    new Map([
      ['b', false],
      ['c', false],
      ['d', true],
    ]),
  ),
  recent: new Set(['d', 'b', 'a', 'c']),
}

test('关键词、种类与各清单取交集，种类下拉和完整汇总保留各自口径', () => {
  const { rows, counts } = searchConnections(indexConnections(profiles), { keyword: '东区', kind: 'mysql' })
  const matches = intersectSummary(Object.freeze(rows), summary)
  assert.deepEqual(ids(rows), ['a', 'b'])
  assert.deepEqual(ids(matches.recent), ['b', 'a'])
  assert.deepEqual(ids(matches.incomplete), ['a', 'b'])
  assert.deepEqual(ids(matches.missingPassword), ['b'])
  assert.deepEqual(ids(matches.unknownPassword), ['a'])
  assert.equal(counts.all, 3)
  assert.equal(counts.mysql, 2)
  assert.equal(summary.total, 5)
  assert.equal(summary.byKind.mysql, 3)
  assert.equal(summary.recent.size, 4)
  assert.equal(summary.incomplete.size, 3)
  assert.equal(summary.missingPassword.size, 2)
})

test('降序保留名称自然排序，最近清单独立排序，清单之间没有隐式排除', () => {
  const { rows } = searchConnections(indexConnections(profiles, 'desc'), { keyword: '东区' })
  const matches = intersectSummary(rows, summary)
  assert.deepEqual(ids(matches.incomplete), ['b', 'c', 'a'])
  assert.deepEqual(ids(matches.recent), ['b', 'a', 'c'])
  assert.deepEqual(ids(matches.missingPassword), ['b', 'c'])
  assert.strictEqual(matches.recent[0], matches.incomplete[0])
})

test('多个表和视图命中只计一个连接，保留原路径，目录失效后移出交集', () => {
  const key = dbKey({ id: 'b', database: 'shop' })
  const catalog = {
    dbs: { b: ['shop', 'archive'] },
    tables: {
      [key]: [
        { name: 'orders', schema: '', view: false },
        { name: 'orders_view', schema: '', view: true },
        { name: 'items', schema: '', view: false },
      ],
    },
    errors: {},
  }
  const find = () =>
    searchConnections(indexConnections(profiles), { keyword: '东区 shop ORDERS', kind: 'mysql' }, catalog)
  const { rows } = find()
  const matches = intersectSummary(rows, summary)
  for (const list of [matches.recent, matches.incomplete, matches.missingPassword]) {
    assert.deepEqual(ids(list), ['b'])
    assert.strictEqual(list[0], rows[0])
    assert.equal(list[0].databases[0].relations.length, 2)
  }
  catalog.errors[key] = '模拟加载失败'
  assert.deepEqual(intersectSummary(find().rows, summary), emptyMatches)
  assert.equal(summary.total, profiles.length)
})

test('零命中不清空原始汇总，清除筛选后恢复各清单', () => {
  const index = indexConnections(profiles)
  for (const query of [{ keyword: '无匹配' }, { keyword: '东区', kind: 'sqlite' }, { kind: 'dm' }]) {
    assert.deepEqual(intersectSummary(searchConnections(index, query).rows, summary), emptyMatches)
  }
  const matches = intersectSummary(searchConnections(index).rows, summary)
  for (const key of Object.keys(matches)) assert.equal(matches[key].length, summary[key].size)
  assert.equal(summary.total, 5)
})

test('国产种类别名查找后仍按真实种类与清单取交集', () => {
  const profiles = [profile('g', 'gaussdb'), profile('o', 'opengauss'), profile('p', 'postgres')]
  const index = indexConnections(profiles)
  const summary = summarizeConnections(profiles)
  const recent = new Set(['p', 'o', 'g'])
  for (const [keyword, kind, id] of [
    ['华为高斯', 'gaussdb', 'g'],
    ['开源高斯', 'opengauss', 'o'],
  ]) {
    const matches = intersectSummary(searchConnections(index, { keyword, kind }).rows, { ...summary, recent })
    assert.deepEqual(ids(matches.recent), [id])
    assert.deepEqual(ids(matches.unknownPassword), [id])
    assert.equal(summary.byKind[kind], 1)
  }
})

test('重新汇总后问题清单随修复和状态变更更新，不复用过期标志', () => {
  const before = summarizeConnections([profile('a', 'mysql', { host: '' })], new Map([['a', false]]))
  const fixed = [profile('a')]
  const after = summarizeConnections(fixed, new Map([['a', true]]))
  assert.equal(after.missingPassword.size, 0)
  assert.equal(after.incomplete.size, 0)
  assert.equal(after.unknownPassword.size, 0)
  assert.deepEqual([...summarizeConnections(fixed).unknownPassword], ['a'])
  assert.deepEqual([...before.missingPassword], ['a'])
  assert.deepEqual([...before.incomplete.keys()], ['a'])
})

test('一万条假连接按种类计数和取交集，长名称不影响计数', () => {
  const profiles = Array.from({ length: 10000 }, (_, i) =>
    profile(String(i), i % 2 ? 'tidb' : 'mysql', { name: i ? '连接' + i : '长'.repeat(2048) }),
  )
  const summary = summarizeConnections(profiles)
  const recent = new Set(['9999', '0', '1'])
  const { rows } = searchConnections(indexConnections(profiles), { kind: 'tidb' })
  const matches = intersectSummary(rows, { ...summary, recent })
  assert.equal(summary.total, 10000)
  assert.equal(summary.byKind.mysql, 5000)
  assert.equal(summary.byKind.tidb, 5000)
  assert.equal(matches.unknownPassword.length, 5000)
  assert.deepEqual(ids(matches.recent), ['9999', '1'])
  assert.equal(profiles[0].name.length, 2048)
})
