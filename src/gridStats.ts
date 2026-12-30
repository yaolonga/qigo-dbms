import type { Cell } from './model'

const decimal = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/

export function columnStats(rows: readonly (readonly Cell[])[], column: number) {
  let nullCount = 0
  let numericCount = 0
  let min = Infinity
  let max = -Infinity
  let sum = 0
  let correction = 0
  let scale = 1
  let maxLength = 0

  for (const row of rows) {
    const value = row[column]
    if (value == null) {
      nullCount++
      continue
    }

    // UTF-16 length is an upper bound. Count code points only for potential new maxima.
    if (value.length > maxLength) {
      let length = 0
      for (const _ of value) length++
      maxLength = Math.max(maxLength, length)
    }

    const text = value.trim()
    if (!decimal.test(text)) continue
    const number = Number(text)
    if (!Number.isFinite(number)) continue
    numericCount++
    min = Math.min(min, number)
    max = Math.max(max, number)

    // Neumaier summation retains small terms when large values cancel. If the sum
    // overflows, halve both terms and keep subsequent additions on the same scale.
    let term = number / scale
    let next = sum + term
    if (!Number.isFinite(next)) {
      scale *= 2
      sum /= 2
      correction /= 2
      term /= 2
      next = sum + term
    }
    correction += Math.abs(sum) >= Math.abs(term) ? sum - next + term : term - next + sum
    sum = next
  }

  // Keep round-off at the endpoints from moving the mean outside the observed range.
  const average = numericCount
    ? Math.max(min, Math.min(max, ((sum + correction) / numericCount) * scale))
    : null
  return {
    rowCount: rows.length,
    nullCount,
    numericCount,
    min: numericCount ? min : null,
    max: numericCount ? max : null,
    average,
    maxLength,
  }
}

export function cellText(value: Cell) {
  return value ?? 'NULL'
}

export function rowToTsv(row: readonly Cell[]) {
  return row
    .map((value) => {
      const text = cellText(value)
      return /[\t\r\n"]/.test(text) ? '"' + text.replaceAll('"', '""') + '"' : text
    })
    .join('\t')
}

export function rowToJson(columns: readonly string[], row: readonly Cell[]) {
  // Keep the positional grid shape so duplicate column names never overwrite a value.
  return JSON.stringify({ columns, rows: [row.map(cellText)] })
}
