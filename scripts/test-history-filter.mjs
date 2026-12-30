// Node 22.14: node --experimental-strip-types --test --test-concurrency=1 scripts/test-history-filter.mjs
import assert from 'node:assert/strict'
import test from 'node:test'
import { filterHistory } from '../src/historyFilter.ts'

const profiles = [
  { id: 'source-a', name: '北区 Sales[1]' },
  { id: 'source-b', name: '演示报表' },
]

function entry(id, time, sql, ok, ms) {
  return Object.freeze({ id, database: 'sample_db', time, sql, ok, ms })
}

const history = Object.freeze([
  entry('source-b', '9:03:04', 'SELECT * FROM sales', false, 10),
  entry('source-a', '10:00:00', "SELECT '.*[1]%_?'", true, 2.5),
  entry('source-b', '11:00:00', "select 'Sales'\n  AS label;", true, 10),
  entry('source-a', '09:03:04', 'SHOW TABLES', false, 0),
  entry('source-b', '10:00:00', 'SELECT 42', true, 2.5),
])
const totals = { all: 5, success: 3, failure: 2 }

function indices(options, entries = history) {
  const { rows } = filterHistory(entries, profiles, options)
  return rows.map((row) => row.index)
}

test('默认按最近记录顺序，跨午夜不按钟面时间重排', () => {
  const overnight = [
    entry('source-a', '00:00:01', 'SELECT 2', true, 2),
    entry('source-b', '23:59:59', 'SELECT 1', true, 1),
  ]
  assert.deepEqual(indices(undefined, overnight), [0, 1])
  assert.deepEqual(indices({ sort: 'timeDesc' }, overnight), [1, 0])
})

test('空历史在筛选和排序后仍返回空列表和零计数', () => {
  for (const sort of ['recent', 'timeAsc', 'timeDesc', 'durationAsc', 'durationDesc']) {
    const result = filterHistory([], [], { keyword: 'select', status: 'failure', sort })
    assert.deepEqual(result, { rows: [], counts: { all: 0, success: 0, failure: 0 } })
  }
})

test('空白等同于未输入，SQL 匹配忽略大小写和关键词首尾空白', () => {
  assert.deepEqual(indices({ keyword: ' \t ' }), [0, 1, 2, 3, 4])
  assert.deepEqual(indices({ keyword: '  sElEcT  ' }), [0, 1, 2, 4])
  assert.deepEqual(indices({ keyword: 'as LABEL' }), [2])
})

test('正则元字符、未闭合方括号和 SQL 通配符均按字面匹配', () => {
  assert.deepEqual(indices({ keyword: '.*[' }), [1])
  assert.deepEqual(indices({ keyword: '%_?' }), [1])
  assert.deepEqual(indices({ keyword: '.*' }), [1])
  assert.deepEqual(indices({ keyword: 'SELECT%' }), [])
})

test('用当前连接名称搜索，排除内部连接 ID 和数据库名', () => {
  assert.deepEqual(indices({ keyword: '北区 sales[1]' }), [1, 3])
  assert.deepEqual(indices({ keyword: '演示' }), [0, 2, 4])
  assert.deepEqual(indices({ keyword: 'source-a' }), [])
  assert.deepEqual(indices({ keyword: 'sample_db' }), [])
  const renamed = [{ id: 'source-b', name: '新名称' }]
  const { rows } = filterHistory(history, renamed, { keyword: '新名称' })
  assert.deepEqual(
    rows.map((row) => row.name),
    ['新名称', '新名称', '新名称'],
  )
})

test('连接名缺失时仍能按 SQL 搜索并复用原记录', () => {
  const { rows } = filterHistory(history, [], { keyword: 'show' })
  assert.equal(rows.length, 1)
  assert.equal(rows[0].name, undefined)
  assert.strictEqual(rows[0].entry, history[3])
  assert.equal(filterHistory(history, [], { keyword: 'undefined' }).rows.length, 0)
})

test('同一条 SQL 和连接名都命中只出现一次，关键词不能跨字段拼接', () => {
  const entries = [entry('source-a', '08:00:00', 'SELECT sales', true, 1)]
  assert.deepEqual(indices({ keyword: 'sales' }, entries), [0])
  assert.deepEqual(indices({ keyword: 'sales北区' }, entries), [])
  assert.deepEqual(indices({ keyword: 'sales 北区' }, entries), [])
})

test('成功、失败分别筛选，统计始终取完整历史', () => {
  assert.deepEqual(indices({ status: 'success' }), [1, 2, 4])
  assert.deepEqual(indices({ status: 'failure' }), [0, 3])
  for (const status of ['all', 'success', 'failure']) {
    assert.deepEqual(filterHistory(history, profiles, { status }).counts, totals)
  }
})

test('SQL 或连接名命中后再与状态取交集，排序不改变计数或回填内容', () => {
  const options = { keyword: 'SALES', status: 'success', sort: 'durationDesc' }
  const { rows, counts } = filterHistory(history, profiles, options)
  assert.deepEqual(counts, totals)
  assert.deepEqual(
    rows.map((row) => row.index),
    [2, 1],
  )
  assert.strictEqual(rows[0].entry, history[2])
  assert.strictEqual(rows[1].entry, history[1])
  assert.deepEqual(indices({ ...options, status: 'failure' }), [0, 3])
})

test('零匹配与空历史可区分，清除关键词和状态后恢复全部记录', () => {
  for (const options of [{ keyword: '无此查询' }, { keyword: 'show', status: 'success' }]) {
    assert.deepEqual(filterHistory(history, profiles, options), { rows: [], counts: totals })
  }
  assert.deepEqual(indices({ keyword: '', status: 'all' }), [0, 1, 2, 3, 4])
})

test('筛选条件不变时按最新历史重算匹配项和总数，先前结果保持独立', () => {
  const options = { keyword: '报表', status: 'failure' }
  const before = filterHistory(history, profiles, options)
  const added = entry('source-b', '12:05:00', 'SELECT false', false, 0.1)
  const after = filterHistory([added, ...history], profiles, options)
  assert.deepEqual(after.counts, { all: 6, success: 3, failure: 3 })
  assert.deepEqual(
    after.rows.map((row) => row.entry),
    [added, history[0]],
  )
  assert.deepEqual(before.counts, totals)
  assert.equal(before.rows.length, 1)
  assert.strictEqual(before.rows[0].entry, history[0])
})

test('时间双向排序按时分秒数值比较，同一时刻保留原顺序', () => {
  assert.deepEqual(indices({ sort: 'timeAsc' }), [0, 3, 1, 4, 2])
  assert.deepEqual(indices({ sort: 'timeDesc' }), [2, 1, 4, 0, 3])
  const times = ['12:02:20', '12:01:30', '12:02:09'].map((time) => ({ ...history[0], time }))
  assert.deepEqual(indices({ sort: 'timeAsc' }, times), [1, 2, 0])
})

test('耗时双向稳定排序包含失败记录、零和小数，不改写输入', () => {
  assert.deepEqual(indices({ sort: 'durationAsc' }), [3, 1, 4, 0, 2])
  assert.deepEqual(indices({ sort: 'durationDesc' }), [0, 2, 1, 4, 3])
  assert.deepEqual(indices(), [0, 1, 2, 3, 4])
})

test('非有限、负数和非数字耗时统一为未知，双向均稳定置尾', () => {
  const values = [NaN, -1, 0, Infinity, 0.25, -Infinity, null, undefined, '30']
  const entries = values.map((ms) => entry('source-b', '12:00:00', 'SELECT 1', true, ms))
  for (const sort of ['durationAsc', 'durationDesc']) {
    const { rows } = filterHistory(entries, profiles, { sort })
    const valid = sort === 'durationAsc' ? [2, 4] : [4, 2]
    assert.deepEqual(
      rows.map((row) => row.index),
      [...valid, 0, 1, 3, 5, 6, 7, 8],
    )
    assert.ok(rows.slice(2).every((row) => row.ms === null))
    assert.ok(rows.every((row) => row.entry === entries[row.index]))
  }
})

test('满 50 条时保留重复 SQL，筛选和同值排序后仍指向各自的原记录', () => {
  const entries = Array.from({ length: 50 }, (_, i) =>
    entry('source-a', '15:00:00', 'SELECT 1', i % 2 === 0, 1),
  )
  const { rows, counts } = filterHistory(entries, profiles, { status: 'failure', sort: 'durationDesc' })
  assert.deepEqual(counts, { all: 50, success: 25, failure: 25 })
  assert.equal(rows.length, 25)
  rows.forEach((row, i) => assert.strictEqual(row.entry, entries[2 * i + 1]))
})
