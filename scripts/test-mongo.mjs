import assert from 'node:assert/strict'
import test from 'node:test'
import { aggregateQuery, findQuery, parseMongoUri } from '../src/mongo.ts'
import { mongoDatabases, mongoDemo } from '../src/mongoDemo.ts'
import { summarizeConnections } from '../src/connectionSummary.ts'
import { sampleProfiles } from '../src/model.ts'

const prefix = ['mongo', 'db', ':', '/', '/'].join('')
test('解析单主机和百分号编码，密码与配置分离', () => {
  const user = ['demo', 'reader'].join('_')
  const password = ['fixture', 'word'].join('@')
  const uri = [
    prefix,
    user,
    ':',
    encodeURIComponent(password),
    '@',
    'localhost',
    ':27018',
    '/shop',
    '?authSource=admin&tls=true&connectTimeoutMS=6500',
  ].join('')
  const parsed = parseMongoUri(uri)
  assert.equal(parsed.password, password)
  assert.deepEqual(parsed.fields, {
    host: 'localhost',
    port: 27018,
    database: 'shop',
    user,
    tls: true,
    timeout_ms: 6500,
    authSource: 'admin',
  })
  assert.equal(JSON.stringify(parsed.fields).includes(password), false)
})

test('默认端口、IPv6、认证库和匿名连接', () => {
  const { fields } = parseMongoUri(prefix + '[::1]/shop')
  assert.equal(fields.host, '[::1]')
  assert.equal(fields.port, 27017)
  assert.equal(fields.authSource, 'shop')
  assert.equal(parseMongoUri(prefix + 'localhost').fields.authSource, 'admin')
  const p = sampleProfiles.find((profile) => profile.driver === 'mongodb')
  assert.equal(summarizeConnections([p]).incomplete.size, 0)
})

test('拒绝多主机、异常路径、重复或不支持的选项，不回显输入', () => {
  for (const suffix of [
    'a,b',
    'localhost:0',
    'localhost/a/b',
    'localhost/a%2Fb',
    'localhost?tls=0',
    'localhost?tls=false&tls=true',
    'localhost?invalid=marker',
    'localhost?connectTimeoutMS=120001',
  ]) {
    assert.throws(
      () => parseMongoUri(prefix + suffix),
      (err) => err.message.includes('URI 无效') && !err.message.includes('marker'),
    )
  }
})

test('校验过滤条件、方向、管道格式、嵌套危险操作和整数精度', () => {
  for (const text of ['{', '[]', 'null', '{"$where":"x"}', '{"a":9007199254740993}']) {
    assert.throws(() => findQuery(text, '', ''))
  }
  assert.throws(() => findQuery('{}', '{"n":0}', ''))
  assert.throws(() => findQuery('{}', '', '[]'))
  for (const text of [
    '{}',
    '[{}]',
    '[{"$out":"a"}]',
    '[{"$lookup":{"pipeline":[{"$merge":"a"}]}}]',
    '[{"$match":{},"$sort":{}}]',
  ]) {
    assert.throws(() => aggregateQuery(text))
  }
  assert.deepEqual(aggregateQuery('[{"$match":{"value":"$out"}}]').pipeline[0].$match, { value: '$out' })
})

test('演示集合、统计和 TTL 索引', () => {
  assert.deepEqual(mongoDatabases('shop'), ['shop', 'analytics'])
  assert.equal(mongoDemo('shop', { action: 'collections' })[0].count, 137)
  assert.equal(mongoDemo('shop', { action: 'stats', collection: 'customers' }).count, 24)
  assert.equal(mongoDemo('analytics', { action: 'indexes', collection: 'events' })[1].ttl_seconds, 86400)
})

const query = (op, skip = 0, limit = 10) => mongoDemo('shop', { ...op, collection: 'orders', skip, limit })
test('演示查询先过滤和排序再投影，翻页无重复', () => {
  const find = findQuery('{"customer.city":"杭州"}', '{"order_no":-1}', '{"order_no":1,"_id":0}')
  const a = query(find),
    b = query(find, 10),
    c = query(find, 20)
  assert.deepEqual(a.documents[0].value, { order_no: 10136 })
  assert.deepEqual(b.documents[0].value, { order_no: 10086 })
  assert.equal(a.has_more, true)
  assert.equal(c.has_more, false)
  assert.equal(c.documents.length, 8)
})
test('演示聚合保留用户阶段顺序，分组计数后分页', () => {
  const grouped = aggregateQuery('[{"$group":{"_id":"$status","n":{"$sum":1}}},{"$sort":{"n":-1}}]')
  assert.equal(query(grouped, 0, 2).has_more, true)
  assert.equal(query(grouped, 2, 2).documents[0].value.n, 45)
  const counted = aggregateQuery('[{"$match":{"status":"已完成"}},{"$limit":12},{"$count":"n"}]')
  assert.deepEqual(query(counted).documents[0].value, { n: 12 })
  assert.throws(() => query(aggregateQuery('[{"$unsupported":1}]')))
})
