import test from 'node:test'
import assert from 'node:assert/strict'
import { perSecond, monitorRows, demoReport } from '../src/monitor.ts'
import { redisSlot, redisProfile, demoTopology } from '../src/redis.ts'

test('rates require two monotonic samples, including exact 64-bit counters', () => {
  assert.equal(perSecond('3', undefined, 100), '—')
  assert.equal(perSecond('12', '20', 1000), '—')
  assert.equal(perSecond('12', '2', 0), '—')
  assert.equal(perSecond('9223372036854775807', '9223372036854775802', 2000), '2.50')
})
test('monitor filters text and sorts durations without mutating source', () => {
  const rows = [
    ['a', '22.8'],
    ['A', '9.2'],
    ['b', null],
  ]
  assert.deepEqual(monitorRows(rows, 'a', { index: 1, desc: false }), [rows[1], rows[0]])
  assert.equal(rows[0][1], '22.8')
})
test('demo removes stopped activity and its lock wait', () => {
  const p = { driver: 'mysql' }
  const before = demoReport(p, 'shop', new Set())
  const after = demoReport(p, 'shop', new Set(['218']))
  assert.equal(before.sessions.rows.length, after.sessions.rows.length + 1)
  assert.equal(after.locks.rows.length, 0)
})
test('demo topology and slots agree with Redis reference hash tags', () => {
  assert.equal(redisSlot('foo'), 12182)
  assert.equal(redisSlot('订单{foo}:1'), 12182)
  const p = redisProfile({ db_index: 4, redis: { mode: 'cluster', nodes: ['[::1]:6379'] } })
  assert.equal(p.db_index, 0)
  const masters = demoTopology(p).nodes.filter((n) => n.role === 'master')
  assert.equal(
    masters.flatMap((n) => n.slots).reduce((sum, [a, b]) => sum + b - a + 1, 0),
    16384,
  )
})
test('Redis form rejects malformed nodes and missing Sentinel name', () => {
  for (const node of ['host:0', 'host:65536', 'user@node:8', 'redis://cache:9', 'host:80/1']) {
    assert.throws(() => redisProfile({ redis: { mode: 'cluster', nodes: [node] } }))
  }
  assert.throws(() => redisProfile({ redis: { mode: 'sentinel', nodes: ['node:8'], master: '' } }))
})
