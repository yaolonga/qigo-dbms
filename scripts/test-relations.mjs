import { test } from 'node:test'
import assert from 'node:assert/strict'
import { joinOptions, removeJoin } from '../src/select.ts'
import { appendKeys, cardHeight, inferKeys, layout, tableId } from '../src/relations.ts'
const table = (name, schema = '') => ({ name, schema, view: false })
test('跨页拼接复合外键，区分重复引用与同名表', () => {
  const keys = new Map()
  appendKeys(keys, [['a', 'x', 'k', 'b', 'a', 'y', 'v', '0']])
  appendKeys(keys, [
    ['a', 'x', 'k', 'c', 'a', 'y', 'u', '0'],
    ['a', 'x', 'k2', 'd', 'a', 'y', 'u', '0'],
    ['b', 'x', 'k', 'e', 'a', 'y', 'v', '0'],
  ])
  assert.equal(keys.size, 3)
  assert.deepEqual([...keys.values()][0].pairs, [
    { from: 'b', to: 'v' },
    { from: 'c', to: 'u' },
  ])
})
test('推断不覆盖真实外键，不跨模式，不连接通用 id', () => {
  const tables = [table('customers'), table('orders'), table('customers', 'b')]
  const [a, b, c] = tables.map(tableId)
  const pk = { name: 'id', pk: 1 }
  const columns = new Map([
    [a, [pk]],
    [b, [pk, { name: 'customer_id', pk: 0 }]],
    [c, [pk]],
  ])
  const links = inferKeys(tables, columns, [])
  assert.deepEqual(links, [{ from: b, to: a, pairs: [{ from: 'customer_id', to: 'id' }], inferred: true }])
  assert.deepEqual(inferKeys(tables, columns, links), [])
})
test('布局处理自环、互相引用、宽表和孤立表', () => {
  const tables = Array.from({ length: 16 }, (_, i) => table(String(i)))
  const ids = tables.map(tableId)
  const columns = new Map(ids.map((id, i) => [id, Array(i * 3).fill({})]))
  const pos = layout(tables, columns, [
    { from: ids[0], to: ids[1] },
    { from: ids[1], to: ids[0] },
    { from: ids[2], to: ids[2] },
  ])
  assert.equal(pos.size, 16)
  for (const [a, p] of pos)
    for (const [b, q] of pos)
      if (a !== b && p.x === q.x && p.y <= q.y) assert.ok(p.y + cardHeight(columns.get(a)) < q.y)
})

test('正向、反向与多表 JOIN 建议保留复合键和模式', () => {
  const parent = table('orders', 'sales')
  const child = table('lines', 'sales')
  const other = table('orders', 'temp')
  const keys = [
    {
      from: tableId(child),
      to: tableId(parent),
      pairs: [
        { from: 'tenant', to: 'org' },
        { from: 'order_id', to: 'id' },
      ],
    },
  ]
  const options = joinOptions([parent, child, other], [other, parent, child], keys)
  assert.equal(options.length, 2)
  assert.equal(options[0].table, child)
  assert.deepEqual(options[0].on, [
    { source: { table: 1, name: 'org' }, column: 'tenant' },
    { source: { table: 1, name: 'id' }, column: 'order_id' },
  ])
  assert.equal(options[1].table, parent)
  assert.deepEqual(options[1].on[1], { source: { table: 2, name: 'order_id' }, column: 'id' })
})
test('删除连接后清理后续输出列、排序及空条件组', () => {
  const items = [0, 1, 2].map((table) => ({ field: { table, name: 'id' } }))
  const plan = {
    joins: [{}, {}],
    columns: items,
    order: items,
    groups: [
      { any: true, rules: items },
      { any: false, rules: items.slice(2) },
    ],
  }
  const result = removeJoin(plan, 1)
  assert.equal(result.joins.length, 1)
  assert.deepEqual(result.columns, items.slice(0, 2))
  assert.deepEqual(result.order, items.slice(0, 2))
  assert.deepEqual(result.groups, [{ any: true, rules: items.slice(0, 2) }])
})
