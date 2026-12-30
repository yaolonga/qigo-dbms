import { isolateHistory } from '@codemirror/commands'
import type { EditorState, TransactionSpec } from '@codemirror/state'
import { formatDialect, mysql, postgresql, sqlite } from 'sql-formatter'
import type { Driver } from './model'

const dialects = { mysql, postgres: postgresql, sqlite }

function quoteEnd(sql: string, start: number, escape: boolean) {
  const close = sql[start] === '[' ? ']' : sql[start]
  for (let i = start + 1; i < sql.length; i++) {
    if (escape && sql[i] === '\\') i++
    else if (sql[i] === close) {
      if (sql[i + 1] === close) {
        i++
        continue
      }
      // PostgreSQL concatenates adjacent literals only across a newline.
      if (close === "'") {
        let next = i + 1
        while (/\s/.test(sql[next] ?? '')) next++
        if (sql[next] === "'" && /[\r\n]/.test(sql.slice(i + 1, next))) {
          i = next
          continue
        }
      }
      return i + 1
    }
  }
  return -1
}

function blockEnd(sql: string, start: number, nested: boolean) {
  let depth = 1
  for (let i = start + 2; i < sql.length; i++) {
    if (sql.startsWith('*/', i)) {
      if (--depth === 0) return i + 2
      i++
    } else if (nested && sql.startsWith('/*', i)) {
      depth++
      i++
    }
  }
  return -1
}

// Start at the beginning of the document, even for a selection. A selection
// that cuts a quoted value or comment must never be parsed as standalone SQL.
function protect(sql: string, driver: Driver | undefined, from: number, to: number) {
  const tokens = new RegExp(
    [
      /\/\* *sql-formatter-disable *\*\/[\s\S]*?(?:\/\* *sql-formatter-enable *\*\/|$)/.source,
      /--|\/\*|#/.source,
      /(?<![\p{L}\p{N}_$])\$(?:[\p{L}_][\p{L}\p{N}_]*)?\$/u.source,
      /(?:(?<![\p{L}\p{N}_$])(?:[enbx]|u&|_\w+))?['"`]|\[/u.source,
      /(?<![:\w$])(?:[:@$][\p{L}\p{N}_]+|\?\d+)/u.source,
      // A keyword used as a result label (e.g. "AS first") determines the displayed column name.
      /(?<![\p{L}\p{N}_$])as\s+([\p{L}_][\p{L}\p{N}_$]*)(?=\s*(?:[,;)]|$|(?:from|where|group|having|order|limit|union|intersect|except)\b))/u
        .source,
    ].join('|'),
    'giu',
  )
  const saved: { marker: string; raw: string }[] = []
  let code = false
  let masked = ''
  let pos = from
  let match
  while ((match = tokens.exec(sql)) && match.index < to) {
    const token = match[0]
    let end = tokens.lastIndex
    const alias = match[1]
    const start = alias ? end - alias.length : match.index
    if (start >= to) break
    const identifierQuote = driver === 'mysql' ? '`' : '"'
    let quote = alias ? identifierQuote : "'"
    let comment = false
    if (token === '#' || token === '--') {
      if (token === '#' && driver && driver !== 'mysql') continue
      while (end < sql.length && !/[\r\n]/.test(sql[end])) end++
      comment = true
    } else if (token.startsWith('/*')) {
      if (token === '/*') end = blockEnd(sql, start, !driver || driver === 'postgres')
      comment = true
    } else if (token.startsWith('$') && token.endsWith('$')) {
      const close = sql.indexOf(token, end)
      if (close < 0) return
      end = close + token.length
    } else if (/['"`\[]$/.test(token)) {
      if (token === '[' && driver === 'postgres') continue
      const delimiter = sql[end - 1]
      const escape = !driver || driver === 'mysql' || /^e'/i.test(token)
      end = quoteEnd(sql, end - 1, escape && (delimiter === "'" || delimiter === '"'))
      if (delimiter !== "'") quote = identifierQuote
    }
    if (end < 0 || end > to) return
    tokens.lastIndex = end
    if (end <= from) continue
    if (start < from) return

    const plain = sql.slice(pos, start)
    if (!comment || plain.trim()) code = true
    const id = saved.length
    const marker = !comment ? quote + id + quote : token.startsWith('/*') ? `/*${id}*/` : `-- ${id}`
    saved.push({ marker, raw: sql.slice(start, end) })
    masked += plain + marker
    pos = end
  }
  const tail = sql.slice(pos, to)
  if (!code && !tail.trim()) return
  return { masked: masked + tail, saved }
}

/** Return just the replacement text for the range, or for the whole document by default. */
export function formatSql(sql: string, driver?: Driver, range?: { from: number; to: number }) {
  const { from, to } = range ?? { from: 0, to: sql.length }
  const input = sql.slice(from, to)
  const parts = protect(sql, driver, from, to)
  if (!parts) return input
  const { masked, saved } = parts
  const options = { dialect: dialects[driver ?? 'sqlite'], keywordCase: 'upper', tabWidth: 2 } as const
  // Some dialects classify these as operators or function names.
  const normalized = masked.replace(
    /(?<![.\p{L}\p{N}_$])(?:is|not|null|like|true|false)(?![\p{L}\p{N}_$])/giu,
    (word) => word.toUpperCase(),
  )
  let output: string
  try {
    output = formatDialect(normalized, options)
    if (output !== normalized && formatDialect(output, options) !== output) return input
  } catch {
    // Incomplete statements are normal while editing.
    return input
  }
  if (from || to < sql.length) {
    // Keep separators at selection edges, especially the newline after --.
    const before = masked.slice(0, masked.length - masked.trimStart().length)
    const after = masked.slice(masked.trimEnd().length)
    const start = from + before.length
    const line = sql.slice(sql.lastIndexOf('\n', start - 1) + 1, start)
    if (/^[ \t]+$/.test(line)) output = output.replaceAll('\n', '\n' + line)
    output = before + output + after
  }

  // All quotes and comments were replaced, so even marker-like input is safe.
  let index = 0
  let valid = true
  const restored = output.replace(/-- \d+|\/\*\d+\*\/|'\d+'|"\d+"|`\d+`/g, (marker) => {
    const item = saved[index++]
    if (marker !== item?.marker) valid = false
    return item?.raw ?? marker
  })
  return valid && index === saved.length ? restored : input
}

export function sqlFormatEdit(state: EditorState, driver: Driver): TransactionSpec | undefined {
  const sql = state.doc.toString()
  const { main } = state.selection
  const { from, to } = main.empty ? { from: 0, to: sql.length } : main
  const insert = formatSql(sql, driver, { from, to })
  if (insert === sql.slice(from, to)) return
  // CodeMirror maps both ends of the selected range through this replacement.
  return {
    changes: { from, to, insert },
    annotations: isolateHistory.of('full'),
    scrollIntoView: true,
  }
}
