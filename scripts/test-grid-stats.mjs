// Node 22.14: node --experimental-strip-types --test --test-concurrency=1 scripts/test-grid-stats.mjs
import assert from 'node:assert/strict'
import test from 'node:test'
import { cellText, columnStats, rowToJson, rowToTsv } from '../src/gridStats.ts'

const emptyStats = {
  rowCount: 0,
  nullCount: 0,
  numericCount: 0,
  min: null,
  max: null,
  average: null,
  maxLength: 0,
}
const statsFor = (...values) =>
  columnStats(
    values.map((value) => [value]),
    0,
  )

test('混合列只按指定列统计，空串和字面量 NULL 都是文本', () => {
  const rows = Object.freeze([
    Object.freeze(['9999', '5.5']),
    Object.freeze(['-99', '-2.5']),
    Object.freeze(['8', null]),
    Object.freeze([null, '一段普通文本']),
    Object.freeze(['', '']),
    Object.freeze(['4', 'NULL']),
  ])
  assert.deepEqual(columnStats(rows, 1), {
    rowCount: 6,
    nullCount: 1,
    numericCount: 2,
    min: -2.5,
    max: 5.5,
    average: 1.5,
    maxLength: 6,
  })
})

test('空结果没有极值或平均值', () => {
  assert.deepEqual(columnStats([], 0), emptyStats)
})

test('全 NULL 的文本最长长度为零', () => {
  assert.deepEqual(statsFor(null, null, null), { ...emptyStats, rowCount: 3, nullCount: 3 })
})

test('空串、空白和纯文本列没有数值', () => {
  assert.deepEqual(statsFor('', '  ', '\t', '文字'), { ...emptyStats, rowCount: 4, maxLength: 2 })
})

test('识别符号、前导零、两种省略写法的小数、指数和首尾空白', () => {
  const values = ['+0012', '-.5', '2.', '\t.50 ', ' 1.2e+2 ', '-25E-1', '+0', '1.e1']
  const stats = statsFor(...values)
  assert.equal(stats.numericCount, values.length)
  assert.equal(stats.min, -2.5)
  assert.equal(stats.max, 120)
  assert.ok(Math.abs(stats.average - 141.5 / values.length) < 1e-12)
  assert.equal(stats.maxLength, 8)
})

test('只接受完整、有限的十进制数', () => {
  const values = [
    '1天',
    '2.3.4',
    '1e',
    '.e4',
    '.',
    '-',
    '1e+',
    '3 4',
    '1,200',
    '1_000',
    '0xFF',
    '0o10',
    '0b10',
    'NaN',
    'Infinity',
    '-Infinity',
    '1e9999',
    '2026-12-30',
  ]
  const stats = statsFor(...values)
  assert.deepEqual(stats, { ...emptyStats, rowCount: values.length, maxLength: 10 })
})

test('零与重复值均参与平均，按原始文本计算长度', () => {
  assert.deepEqual(statsFor('0', '00', ' 0.000 ', '4', '4'), {
    rowCount: 5,
    nullCount: 0,
    numericCount: 5,
    min: 0,
    max: 4,
    average: 1.6,
    maxLength: 7,
  })
})

test('全负数的最大值不被零覆盖，仅一个数值时平均值等于自身', () => {
  const { min, max, average } = statsFor('-6', '-3', '-9')
  assert.deepEqual([min, max, average], [-9, -3, -6])
  assert.equal(statsFor(null, '字', '-7.25').average, -7.25)
})

test('同号极大数相加溢出及异号极大数求平均时，结果落在最小值与最大值之间', () => {
  const max = String(Number.MAX_VALUE)
  assert.equal(statsFor(max, max).average, Number.MAX_VALUE)
  assert.equal(statsFor(max, max, max, max, max).average, Number.MAX_VALUE)
  assert.equal(statsFor(max, '-' + max).average, 0)
  assert.equal(statsFor('-' + max, max).average, 0)
})

test('大数相消时保留小数值，部分和溢出后仍能相消', () => {
  assert.equal(statsFor('1', '-1e308', '1e308').average, 1 / 3)
  assert.equal(statsFor('1e308', '1', '-1e308').average, 1 / 3)
  assert.equal(statsFor('1e308', '1e308', '1', '-1e308', '-1e308').average, 1 / 5)
})

test('按 Unicode 码点计长，含补充平面字符、组合符号和换行', () => {
  assert.equal(statsFor('中文', '😀😀', '𠮷').maxLength, 2)
  assert.equal(statsFor('𠮷a', 'e\u0301', '😀😀😀', 'abcd').maxLength, 4)
  assert.equal(statsFor('e\u0301', '\r\n😀').maxLength, 3)
})

test('大结果集只访问目标列，每条已加载记录读一次', () => {
  let reads = 0
  const row = Object.freeze({
    get 0() {
      assert.fail('不需要读取其他列')
    },
    get 1() {
      return String(++reads)
    },
  })
  const rows = Object.freeze(Array(100_000).fill(row))
  const stats = columnStats(rows, 1)
  assert.equal(reads, rows.length)
  assert.deepEqual(stats, {
    rowCount: rows.length,
    nullCount: 0,
    numericCount: rows.length,
    min: 1,
    max: rows.length,
    average: (rows.length + 1) / 2,
    maxLength: 6,
  })
})

test('三种复制都保留原始文本，NULL 与字面量 NULL 复制结果一致', () => {
  const columns = ['a', 'b', 'c', 'd', 'e', 'f']
  const row = Object.freeze([null, 'NULL', '', '  ', '001.20', '9223372036854775807'])
  const values = ['NULL', 'NULL', '', '  ', '001.20', '9223372036854775807']
  assert.deepEqual(row.map(cellText), values)
  assert.equal(rowToTsv(row), values.join('\t'))
  assert.deepEqual(JSON.parse(rowToJson(columns, row)), { columns, rows: [values] })
})

test('TSV 用双引号包住制表符、CR、LF、CRLF 和引号，字段内双写引号', () => {
  const row = ['a\tb', 'a\rb', 'c\nd', 'e\r\nf', 'a"b', '"\t"\n', '中,文']
  assert.equal(rowToTsv(row), '"a\tb"\t"a\rb"\t"c\nd"\t"e\r\nf"\t"a""b"\t"""\t""\n"\t中,文')
})

test('TSV 保留首尾空字段、连续分隔符和反斜杠，不追加行尾', () => {
  assert.equal(rowToTsv(['', 'a\\tb', '', '', '😀', '']), '\ta\\tb\t\t\t😀\t')
  assert.equal(rowToTsv([null]), 'NULL')
  assert.equal(rowToTsv([]), '')
})

test('JSON 保留列序、重名和空列名，特殊键、引号和换行可往返', () => {
  const columns = Object.freeze(['id', 'id', '', '__proto__', '1', 'a"b\n'])
  const row = Object.freeze(['01', '02', '\0', '值', '1e30', '"😀"\t\\\r\n'])
  const text = rowToJson(columns, row)
  assert.doesNotMatch(text, /[\r\n\t\0]/)
  assert.deepEqual(JSON.parse(text), { columns, rows: [row] })
  assert.deepEqual(JSON.parse(rowToJson([], [])), { columns: [], rows: [[]] })
})
