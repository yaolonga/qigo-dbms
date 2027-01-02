import { Channel, invoke } from '@tauri-apps/api/core'
import { demo, request } from './api'
import type { Cell, Grid, Relation, Target } from './model'

export const formats = { csv: 'CSV', xlsx: 'Excel (.xlsx)', json: 'JSON', sql: 'SQL 脚本' }
export type Format = keyof typeof formats
export type ExportPlan = {
  format: Format
  tables: Relation[]
  ddl: boolean
  data: boolean
  batch: number
  limit: number
}
export type ImportPlan = {
  format: Format
  table?: Relation
  mapping: (string | null)[]
  skip: boolean
  confirmed: boolean
}
export type Preview = Pick<Grid, 'columns' | 'rows'> & {
  types: string[]
  statements: number
  risks: number
  warnings: string[]
}
export type Selection = { name: string; ticket: number; preview: Preview }
export type Progress = { rows: number; tables: number; table: string }
export type Report = { rows: number; tables: number; skipped: number; errors: string[]; truncated: string[] }

export function runCodec(action: string, input: ArrayBuffer) {
  return new Promise<ArrayBuffer>((resolve, reject) => {
    const worker = new Worker(new URL('./transfer.worker.ts', import.meta.url), { type: 'module' })
    worker.onmessage = ({ data }) => {
      worker.terminate()
      if (data.error) reject(data.error)
      else resolve(data.output)
    }
    worker.onerror = () => {
      worker.terminate()
      reject(Error('演示格式模块加载失败'))
    }
    worker.postMessage({ action, input }, [input])
  })
}

export async function chooseFile(target: Target, format: Format, file?: File): Promise<Selection | null> {
  if (!demo) return invoke('preview_import', { ...target, format })
  if (!file) return null
  if (!file.name.toLowerCase().endsWith('.' + format)) throw Error('文件扩展名与选择的格式不符')
  if (file.size > 16 * 1024 * 1024) throw Error('演示模式最多预览 16 MiB 文件')
  const bytes = await runCodec(JSON.stringify(format), await file.arrayBuffer())
  return { name: file.name, ticket: 0, preview: JSON.parse(new TextDecoder().decode(bytes)) }
}

export function discard(ticket?: number) {
  if (ticket) void invoke('discard_import', { ticket }).catch(() => {})
}

export async function sample(target: Target, table: Relation): Promise<Grid> {
  if (!demo) return invoke('preview_export', { ...target, table })
  return request(target, { kind: 'browse', table, page: 1, size: 5 })
}

function channel(update: (progress: Progress) => void) {
  const progress = new Channel<Progress>()
  progress.onmessage = update
  return progress
}

export async function importFile(
  target: Target,
  ticket: number,
  plan: ImportPlan,
  update: (p: Progress) => void,
): Promise<Report> {
  if (demo) throw Error('演示模式仅支持预览')
  return invoke('import_file', { ...target, ticket, plan, progress: channel(update) })
}

export async function exportFile(
  target: Target,
  plan: ExportPlan,
  update: (p: Progress) => void,
): Promise<Report | null> {
  if (!demo) return invoke('export_file', { ...target, plan, progress: channel(update) })
  const result: Report = { rows: 0, tables: 0, skipped: 0, errors: [], truncated: [] }
  const definitions: BlobPart[] = []
  const parts: BlobPart[] = []
  const sql = plan.format === 'sql'
  if (sql) definitions.push('BEGIN;\nPRAGMA defer_foreign_keys = ON;\n')
  for (const table of plan.tables) {
    if (plan.ddl) {
      const name = table.name.replaceAll("'", "''")
      const schema = await request(target, {
        kind: 'query',
        sql: "SELECT sql FROM sqlite_schema WHERE type='table' AND name='" + name + "'",
      })
      if (!schema.rows[0]?.[0]) throw Error('缺少演示表结构')
      definitions.push(schema.rows[0][0], ';\n')
    }
    let columns: string[] = []
    let rows: Cell[][] = []
    if (plan.data) {
      const page = await request(target, { kind: 'browse', table, page: 1, size: plan.limit })
      columns = page.columns
      rows = page.rows
      if ((page.total ?? 0) > rows.length) result.truncated.push(table.name)
      const input = JSON.stringify({ plan: { ...plan, ddl: false, tables: [table] }, columns, rows, ddl: '' })
      parts.push(await runCodec('export', new TextEncoder().encode(input).buffer))
    }
    result.rows += rows.length
    result.tables++
    update({ ...result, table: table.name })
  }
  if (sql) parts.push('COMMIT;\n')
  const link = document.createElement('a')
  link.href = URL.createObjectURL(new Blob([...definitions, ...parts], { type: 'application/octet-stream' }))
  link.download =
    (plan.tables.length === 1 ? plan.tables[0].name.replace(/[\\/:*?"<>|]/g, '_') : 'qigo-dump') +
    '.' +
    plan.format
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 30000)
  return result
}
