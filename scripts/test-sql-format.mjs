// Node 22.14: node --experimental-strip-types --test --test-concurrency=1 scripts/test-sql-format.mjs
import assert from 'node:assert/strict'
import test from 'node:test'
import { history, undo, undoDepth } from '@codemirror/commands'
import { EditorSelection, EditorState } from '@codemirror/state'
import initSqlJs from 'sql.js'
import { formatSql, sqlFormatEdit } from '../src/sqlFormat.ts'

// Check the second pass for every fixture, including incomplete input.
function format(input, driver) {
  const output = formatSql(input, driver)
  assert.equal(formatSql(output, driver), output, '再次格式化不应改变文本')
  return output
}

test('主要子句、列表、复合 JOIN、比较和排序按层级排版', () => {
  const input =
    'sEleCt t.a,b.id from t inner join b on b.id=t.id left outer join c on c.id=b.id ' +
    'where t.id>1 group   by t.a,b.id having count(*)>2 order by b.id desc limit 5;'
  assert.equal(
    format(input),
    `SELECT
  t.a,
  b.id
FROM
  t
  INNER JOIN b ON b.id = t.id
  LEFT OUTER JOIN c ON c.id = b.id
WHERE
  t.id > 1
GROUP BY
  t.a,
  b.id
HAVING
  count(*) > 2
ORDER BY
  b.id DESC
LIMIT
  5;`,
  )
})

for (const driver of ['sqlite', 'postgres', 'mysql']) {
  test(`${driver} 关键字、逻辑条件和 LIMIT OFFSET，保留标识符大小写`, () => {
    const input =
      "select UserID from Demo where Label like 'a%' and Qty is not null or Qty=0 order by UserID asc limit 10 offset 2"
    assert.equal(
      format(input, driver),
      `SELECT
  UserID
FROM
  Demo
WHERE
  Label LIKE 'a%'
  AND Qty IS NOT NULL
  OR Qty = 0
ORDER BY
  UserID ASC
LIMIT
  10
OFFSET
  2`,
    )
  })
}

test('嵌套派生表和 IN 子查询逐级缩进，右括号回到外层', () => {
  assert.equal(
    format('select x from (select y from t where z in (select id from t2)) as s;'),
    `SELECT
  x
FROM
  (
    SELECT
      y
    FROM
      t
    WHERE
      z IN (
        SELECT
          id
        FROM
          t2
      )
  ) AS s;`,
  )
})

test('CTE 与外层查询各自排版，函数括号保持紧凑', () => {
  const input =
    'with totals as (select id,sum(price) as total from items group by id) select * from totals where total>5;'
  assert.equal(
    format(input, 'postgres'),
    `WITH
  totals AS (
    SELECT
      id,
      sum(price) AS total
    FROM
      items
    GROUP BY
      id
  )
SELECT
  *
FROM
  totals
WHERE
  total > 5;`,
  )
})

test('多条语句、UNION ALL 与字符串中的分号互不干扰', () => {
  const input = "select 'from; where';select 1 union all select 2 order by 1 limit 2;"
  assert.equal(
    format(input),
    "SELECT\n  'from; where';\n\nSELECT\n  1\nUNION ALL\nSELECT\n  2\nORDER BY\n  1\nLIMIT\n  2;",
  )
})

test('UPDATE 和 DELETE 保留 SET、WHERE 与语句边界', () => {
  const input = "update foo set s='x', b=1 where c is not null;delete from t where x=1"
  assert.equal(
    format(input, 'mysql'),
    "UPDATE foo\nSET\n  s = 'x',\n  b = 1\nWHERE\n  c IS NOT NULL;\n\nDELETE FROM t\nWHERE\n  x = 1",
  )
})

test('字符串内的双写引号、换行、空格、注释符、中文与美元符号逐字保留', () => {
  const raw = "'  我''m -- where /* hi */\n   select \r\n $& $1 $$  '"
  assert.equal(format(`select ${raw} as s from t`), `SELECT\n  ${raw} AS s\nFROM\n  t`)
})

test('SQLite 双引号、方括号、反引号、转义和保留字列名', () => {
  const ids = ['"from""Where"', '[order by]', '`select`', 't."group by"']
  const input = `select ${ids.join(',')} from "Table" t`
  assert.equal(format(input, 'sqlite'), `SELECT\n  ${ids.join(',\n  ')}\nFROM\n  "Table" t`)
})

test('MySQL 反斜杠、反引号、字符集前缀与二进制字面量', () => {
  const values = [
    "'can\\'t  from'",
    "'end\\\\'",
    '`my``where`',
    "_utf8mb4'-- where'",
    "N'hi'",
    "X'FF'",
    "B'00'",
  ]
  const input = `select ${values.join(',')} from ` + '`order`.`table`'
  assert.equal(format(input, 'mysql'), `SELECT\n  ${values.join(',\n  ')}\nFROM\n` + '  `order`.`table`')
})

test('PostgreSQL 美元引号、带标签的函数体、E 字符串和位置参数', () => {
  const values = [
    "$$'select' -- 嵌入\n  from$$",
    "$body$/* where */ 'x'; select 1; $body$",
    "E'can\\'t'",
    '$1::text',
  ]
  assert.equal(
    format(`select ${values.join(',')} from t`, 'postgres'),
    `SELECT\n  ${values.join(',\n  ')}\nFROM\n  t`,
  )
})

test('PostgreSQL 保留相邻字符串间有语义的换行和普通字符串末尾反斜杠', () => {
  const raw = "'a' \n  'b'\n  'from', 'path\\'"
  assert.equal(
    format(`select ${raw} from t`, 'postgres'),
    "SELECT\n  'a' \n  'b'\n  'from',\n  'path\\'\nFROM\n  t",
  )
})

test('PostgreSQL JSON 运算符和数组下标不会被识别为 MySQL 注释或引用名', () => {
  assert.equal(
    format("select data#>>'{where}', arr[1] from t where x=true", 'postgres'),
    "SELECT\n  data #>> '{where}',\n  arr[1]\nFROM\n  t\nWHERE\n  x = TRUE",
  )
})

test('命名参数中的关键词、序号、问号和类型转换保持原样', () => {
  assert.equal(
    format('select :where,@from,?1,$name,:null from t where id=:id', 'sqlite'),
    'SELECT\n  :where,\n  @from,\n  ?1,\n  $name,\n  :null\nFROM\n  t\nWHERE\n  id = :id',
  )
})

test('SQLite 的显式列别名与关键字同名时仍保留原大小写', () => {
  const input = 'select ?1 as first, ?2 as Last, cast(?1+?2 as decimal(5,2)) as total where ?1>0'
  assert.equal(
    format(input, 'sqlite'),
    'SELECT\n  ?1 AS first,\n  ?2 AS Last,\n  cast(?1 + ?2 AS decimal(5, 2)) AS total\nWHERE\n  ?1 > 0',
  )
})

for (const [kind, gap] of [
  ['无注释', ' '],
  ['有块注释', ' /* 保留 */ '],
  ['有行注释', ' -- 保留\n'],
]) {
  test(`SQLite 别名与 FROM 之间${kind}时，first 与 "first" 的列名和值不变`, async () => {
    const SQL = await initSqlJs()
    const db = new SQL.Database()
    try {
      for (const alias of ['"first"', 'first']) {
        const input = `select 1 as ${alias}${gap}from (select 1);`
        const output = format(input, 'sqlite')
        assert.deepEqual(db.exec(output), db.exec(input), input)
        assert.equal(output, `SELECT\n  1 AS ${alias}${gap.trimEnd()}\nFROM\n  (\n    SELECT\n      1\n  );`)
      }
    } finally {
      db.close()
    }
  })
}

test('别名紧邻连续注释时保留混合大小写、参数、行尾空白和下一行子句', () => {
  const input = 'select :where as FiRsT/* a */,?1 as LaSt/* b */-- c  \r\nfrom t'
  const expected = 'SELECT\n  :where AS FiRsT /* a */,\n  ?1 AS LaSt /* b */ -- c  \nFROM\n  t'
  assert.equal(format(input), expected)
  assert.equal(format(input, 'sqlite'), expected)
  assert.equal(format('select 1 as fiRst -- 尾部  ', 'sqlite'), 'SELECT\n  1 AS fiRst -- 尾部  ')
})

test('SQLite 别名与 WINDOW 子句之间的注释不改变列名', () => {
  assert.equal(
    format('select 1 as fIrSt/* 保留 */ window w as ();', 'sqlite'),
    'SELECT\n  1 AS fIrSt /* 保留 */\nWINDOW\n  w AS ();',
  )
})

test('PostgreSQL 嵌套块注释和 MySQL # 行注释前的别名不参与关键字转换', () => {
  assert.equal(
    format('select $1::text as TrUe /* 外 /* 内 */ 层 */ from t', 'postgres'),
    'SELECT\n  $1::text AS TrUe /* 外 /* 内 */ 层 */\nFROM\n  t',
  )
  assert.equal(
    format('select ? as FaLsE # 保留  \nfrom t', 'mysql'),
    'SELECT\n  ? AS FaLsE # 保留  \nFROM\n  t',
  )
})

test('AS SELECT 后的注释不会让 SELECT 被当成别名', () => {
  assert.equal(
    format('create view v as select /* 保留 */ 1 as x;', 'sqlite'),
    'CREATE VIEW v AS\nSELECT\n  /* 保留 */\n  1 AS x;',
  )
})

test('行注释保留末尾空白，不吞掉下一行的语句', () => {
  const note = "-- select ' /* order by   "
  const tail = '-- limit 5 \t '
  const input = `select 1 ${note}\r\nfrom t where n=2 ${tail}`
  assert.equal(format(input), `SELECT\n  1 ${note}\nFROM\n  t\nWHERE\n  n = 2 ${tail}`)
})

test('MySQL # 注释的内容与末尾空格保留', () => {
  const input = "select '#from' # don't touch  \nfrom t # end  "
  assert.equal(format(input, 'mysql'), "SELECT\n  '#from' # don't touch  \nFROM\n  t # end  ")
})

test('多行块注释、内部空行、缩进与嵌套注释逐字保留', () => {
  const block = "/* from ' \r\n   * a  \n\n    /* select */\n     where */"
  assert.equal(format(`select 1 ${block} from t`, 'postgres'), `SELECT\n  1 ${block}\nFROM\n  t`)
})

test('保留已有的局部禁用格式化指令及其中的 SQL', () => {
  const raw = '/* sql-formatter-disable */ from  t   where x >  0 /* sql-formatter-enable */'
  assert.equal(format(`select a ${raw} order by id`), `SELECT\n  a ${raw}\nORDER BY\n  id`)
})

test('与内部占位内容相似的引号和注释不会串位', () => {
  const input = "select - -1 as n, '0', -- 2\n \"3\", /*4*/ '5' from t;"
  assert.equal(format(input), "SELECT\n  - -1 AS n,\n  '0', -- 2\n  \"3\",\n  /*4*/\n  '5'\nFROM\n  t;")
})

test('空串、纯空白、纯注释均原样返回', () => {
  for (const input of [
    '',
    ' \r\n  \t',
    ' -- where  \n',
    '/* from\n  hi */\n -- a  \n  ',
    '# select\n  /* hi */',
  ]) {
    assert.equal(format(input), input)
  }
})

test('未闭合引号、异常转义、块注释和美元引号保持整个输入不变', () => {
  for (const broken of [
    "'where",
    "'who''s",
    '"select',
    '`from',
    '[order',
    "'x\\'",
    '/* a',
    '1 as first /* 未闭合',
    '$$x',
    '$tag$a$other$',
  ]) {
    const input = 'select 1; select ' + broken + ' from t'
    assert.equal(format(input), input)
  }
})

test('解析失败时保留正在编辑的不完整语句', () => {
  const input = "select (select 'from' from t"
  assert.equal(format(input), input)
})

function selectedState(prefix, selected, suffix, backwards = false) {
  const from = prefix.length
  const to = from + selected.length
  return EditorState.create({
    doc: prefix + selected + suffix,
    selection: backwards ? { anchor: to, head: from } : { anchor: from, head: to },
    extensions: [history()],
  })
}

function applied(state, driver = 'sqlite') {
  const edit = sqlFormatEdit(state, driver)
  assert.ok(edit)
  const transaction = state.update(edit)
  assert.ok(transaction.docChanged)
  assert.equal(sqlFormatEdit(transaction.state, driver), undefined, '再次点击不应产生编辑事务')
  return transaction.state
}

test('CodeMirror 无选区时替换全文，保留单个光标', () => {
  const state = selectedState('se', '', 'lect id from t;select 2;')
  const next = applied(state)
  assert.equal(next.doc.toString(), 'SELECT\n  id\nFROM\n  t;\n\nSELECT\n  2;')
  assert.ok(next.selection.main.empty)
})

test('CodeMirror 输入、格式化、紧接着输入可以分别撤销', () => {
  const original = 'select x from t'
  const initial = EditorState.create({ extensions: [history()] })
  const typed = initial.update({ changes: { from: 0, insert: original }, userEvent: 'input.type' }).state
  const next = applied(typed)
  const added = next.update({
    changes: { from: next.doc.length, insert: ';' },
    userEvent: 'input.type',
  }).state
  assert.equal(undoDepth(added), 3)
  let state = added
  for (const expected of [next.doc.toString(), original, '']) {
    assert.ok(
      undo({
        state,
        dispatch: (tr) => {
          state = tr.state
        },
      }),
    )
    assert.equal(state.doc.toString(), expected)
  }
})

test('CodeMirror 只格式化运行按钮读取的主选区，其他选区位置自动跟随', () => {
  const state = EditorState.create({
    doc: 'select * from t;\nselect 2;',
    selection: EditorSelection.create([EditorSelection.range(0, 16), EditorSelection.range(17, 26)], 0),
    extensions: [EditorState.allowMultipleSelections.of(true)],
  })
  const next = applied(state)
  assert.equal(next.selection.mainIndex, 0)
  assert.deepEqual(
    next.selection.ranges.map(({ from, to }) => next.sliceDoc(from, to)),
    ['SELECT\n  *\nFROM\n  t;', 'select 2;'],
  )
})

for (const backwards of [false, true]) {
  test(`CodeMirror ${backwards ? '反向' : '正向'}选区只改选中内容，保持方向及下次运行范围`, () => {
    const prefix = "select '示例 🐈';\n    "
    const suffix = "select 'unfinished"
    const state = selectedState(prefix, 'select id from t;\n', suffix, backwards)
    const next = applied(state)
    const formatted = 'SELECT\n      id\n    FROM\n      t;\n'
    assert.equal(next.doc.toString(), prefix + formatted + suffix)
    const { from, to, anchor, head } = next.selection.main
    assert.equal(next.sliceDoc(from, to), formatted)
    assert.equal(anchor > head, backwards)
    assert.equal(undoDepth(next), 1)
    let restored
    assert.ok(
      undo({
        state: next,
        dispatch: (tr) => {
          restored = tr.state
        },
      }),
    )
    assert.ok(restored.doc.eq(state.doc))
    assert.ok(restored.selection.eq(state.selection))
  })
}

test('CodeMirror 保留选区首尾的分隔空白，行注释不会吞掉选区后的 SQL', () => {
  const next = applied(selectedState('select 1;\n', '  select 2 -- note  \n', 'select 3;'))
  assert.equal(next.doc.toString(), 'select 1;\n  SELECT\n    2 -- note  \nselect 3;')
  const middle = applied(selectedState('select a', ' from t ', 'where n=1'))
  assert.equal(middle.doc.toString(), 'select a FROM\n  t where n=1')
})

test('CodeMirror 选区在别名后结束时保留大小写，切入别名或注释则不改动', () => {
  const prefix = 'select 0;\n  '
  const selected = 'select 1 as fIrSt'
  const suffix = ' /* 保留 */ from t;'
  const next = applied(selectedState(prefix, selected, suffix, true))
  assert.equal(next.doc.toString(), prefix + 'SELECT\n    1 AS fIrSt' + suffix)
  const sql = selected + suffix
  for (const cut of [selected.length - 1, sql.indexOf('保留')]) {
    const state = selectedState(prefix, sql.slice(0, cut), sql.slice(cut))
    assert.equal(sqlFormatEdit(state, 'sqlite'), undefined)
  }
})

test('CodeMirror 不将空白选区或纯注释选区回退为全文', () => {
  for (const selected of ['   ', '\n\t', '/* select */', '-- from']) {
    assert.equal(sqlFormatEdit(selectedState('select 1;', selected, '\nselect 2;'), 'mysql'), undefined)
  }
})

test('CodeMirror 选区起点或终点落在已保护内容内部时不改动', () => {
  for (const [prefix, suffix] of [
    ["select '", "'"],
    ['select "x ', '"'],
    ['/* ', ' */'],
    ['-- ', '\n'],
    ['select $x$', '$x$'],
  ]) {
    const selected = 'select a from t'
    assert.equal(sqlFormatEdit(selectedState(prefix, selected, suffix), 'postgres'), undefined)
    assert.equal(sqlFormatEdit(selectedState('', prefix + selected, suffix), 'postgres'), undefined)
  }
})
