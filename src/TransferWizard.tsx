import { useEffect, useRef, useState } from 'react'
import { ArrowRight, CheckCircle2, Download, FileUp, FolderOpen, TriangleAlert, Upload } from 'lucide-react'
import { demo, request } from './api'
import { titleOf, type Column, type Grid, type Relation, type Scope } from './model'
import { Modal } from './ui'
import {
  chooseFile,
  discard,
  exportFile,
  formats,
  importFile,
  sample,
  type Format,
  type Progress,
  type Report,
  type Selection,
} from './transfer'
import './transfer.css'

type Props = { scope: Scope; connection: string; close: () => void; refresh: () => void }
type Sample = Pick<Grid, 'columns' | 'rows'>

function PreviewGrid({ data }: { data: Sample }) {
  return (
    <div className="io-grid">
      <table aria-label="预览数据">
        <thead>
          <tr>
            {data.columns.map((c, i) => (
              <th key={i}>{c || '第 ' + (i + 1) + ' 列'}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {data.rows.map((row, i) => (
            <tr key={i}>
              {row.map((v, j) => (
                <td key={j} title={v ?? 'NULL'}>
                  {v === null ? <em>NULL</em> : v === '' ? <em>空串</em> : v}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {!data.rows.length && <p className="note">没有数据行</p>}
    </div>
  )
}

// Keep the number of live dropdowns bounded even for wide spreadsheets.
function Mapping({
  file,
  columns,
  mapping,
  setMapping,
}: {
  file: Selection['preview']
  columns: Column[]
  mapping: (string | null)[]
  setMapping: (values: (string | null)[]) => void
}) {
  const [start, setStart] = useState(0)
  const size = 12
  return (
    <>
      <div className="io-caption">
        <h3>
          列映射 <small>按位置匹配，未映射的列会忽略</small>
        </h3>
        {mapping.length > size && (
          <select aria-label="列映射范围" value={start} onChange={(e) => setStart(Number(e.target.value))}>
            {Array.from({ length: Math.ceil(mapping.length / size) }, (_, i) => i * size).map((n) => (
              <option key={n} value={n}>
                第 {n + 1} 至 {Math.min(n + size, mapping.length)} 列
              </option>
            ))}
          </select>
        )}
      </div>
      <div className="io-map" key={start}>
        {file.columns.slice(start, start + size).map((name, offset) => {
          const i = start + offset
          return (
            <div key={i}>
              <span>
                {i + 1}. {name || '未命名'}
              </span>
              <small>{file.types[i]}</small>
              <ArrowRight />
              <select
                aria-label={'第 ' + (i + 1) + ' 列映射'}
                value={mapping[i] ?? ''}
                onChange={(e) => setMapping(mapping.map((v, j) => (i === j ? e.target.value || null : v)))}
              >
                <option value="">忽略此列</option>
                {columns.map((c) => (
                  <option key={c.name} value={c.name}>
                    {c.name} · {c.dataType}
                    {c.nullable ? '' : ' *'}
                  </option>
                ))}
              </select>
            </div>
          )
        })}
      </div>
    </>
  )
}

function Result({ report, message, unit }: { report: Report; message: string; unit: string }) {
  return (
    <div className="io-result" role="status">
      <CheckCircle2 />
      <h3>{message}</h3>
      <p>
        {report.tables > 0 && report.tables + ' 张表 · '}
        {report.rows.toLocaleString()} {unit}
        {report.skipped > 0 && ' · 已跳过 ' + report.skipped + ' 行'}
      </p>
      {!!report.truncated.length && (
        <div className="io-warning">下列表超出上限，仅导出了指定行数。{report.truncated.join('、')}</div>
      )}
      {!!report.errors.length && (
        <div className="io-warning">
          错误明细（最多 50 条）
          {report.errors.map((e) => (
            <p key={e}>{e}</p>
          ))}
        </div>
      )}
    </div>
  )
}

export function TransferWizard({ scope, connection, close, refresh }: Props) {
  const { id, database } = scope
  const target = { id, database }
  const [mode, setMode] = useState<'export' | 'import'>('export')
  const [format, setFormat] = useState<Format>('csv')
  const [tables, setTables] = useState<Relation[]>([])
  const [index, setIndex] = useState(0)
  const [range, setRange] = useState('one')
  const [picked, setPicked] = useState<number[]>([])
  const [contents, setContents] = useState('both')
  const [batch, setBatch] = useState(100)
  const max = demo ? 1000 : 1000000
  const [limit, setLimit] = useState(max)
  const [preview, setPreview] = useState<Sample>()
  const [selection, setSelection] = useState<Selection>()
  const [columns, setColumns] = useState<Column[]>([])
  const [mapping, setMapping] = useState<(string | null)[]>([])
  const [skip, setSkip] = useState(false)
  const [confirmed, setConfirmed] = useState(false)
  const [busy, setBusy] = useState('正在读取表清单')
  const [error, setError] = useState('')
  const [progress, setProgress] = useState<Progress>()
  const [report, setReport] = useState<Report>()
  const input = useRef<HTMLInputElement>(null)
  const importing = mode === 'import'
  const sql = format === 'sql'
  const script = importing && sql
  const multi = !importing && sql
  const selected =
    !multi || range === 'one'
      ? tables.slice(index, index + 1)
      : range === 'all'
        ? tables
        : tables.filter((_, i) => picked.includes(i))
  const first = selected.includes(tables[index]) ? tables[index] : selected[0]
  const data = !sql || contents !== 'ddl'
  const ddl = sql && contents !== 'data'
  const file = selection?.preview
  const mapped = mapping.filter((v) => v !== null)
  const duplicate = new Set(mapped).size !== mapped.length
  const valid =
    (script || !!first) &&
    (importing ||
      ((!data || (Number.isInteger(limit) && limit >= 1 && limit <= max)) &&
        (!sql || !data || (Number.isInteger(batch) && batch >= 1 && batch <= 1000))))
  const unit = script ? '条语句' : '行'
  const demoPreview = demo && importing

  useEffect(() => {
    let active = true
    request({ id, database }, { kind: 'tables' })
      .then((rows) => {
        if (!active) return
        const list = rows.filter((t) => !t.view)
        const initial = Math.max(
          0,
          list.findIndex((t) => t.schema === scope.table?.schema && t.name === scope.table?.name),
        )
        setTables(list)
        setIndex(initial)
        setPicked([initial])
      })
      .catch((e) => setError(String(e)))
      .finally(() => {
        if (active) setBusy('')
      })
    return () => {
      active = false
    }
  }, [id, database, scope.table])

  useEffect(() => () => discard(selection?.ticket), [selection])

  async function prepare(local?: File) {
    setError('')
    if (demoPreview && !local) {
      input.current?.click()
      return
    }
    setBusy('正在读取预览')
    try {
      if (importing) {
        const writable = script
          ? []
          : (await request(target, { kind: 'describe', table: first })).columns.filter((c) => !c.readOnly)
        const next = await chooseFile(target, format, local)
        if (!next) return
        setSelection(next)
        setColumns(writable)
        setMapping(
          script
            ? []
            : next.preview.columns.map((name) => writable.find((c) => c.name === name)?.name ?? null),
        )
        setConfirmed(false)
        setPreview(next.preview)
      } else if (data) {
        const grid = await sample(target, first)
        setPreview({ ...grid, rows: grid.rows.slice(0, limit) })
      } else {
        const meta = await request(target, { kind: 'describe', table: first })
        setPreview({
          columns: ['列名', '类型', '允许为空', '主键顺序'],
          rows: meta.columns
            .slice(0, 5)
            .map((c) => [c.name, c.dataType, c.nullable ? '是' : '否', String(c.pk || '—')]),
        })
      }
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy('')
    }
  }

  async function run() {
    setError('')
    setBusy(importing ? '正在导入' : demo ? '正在生成下载文件' : '正在选择位置并导出')
    setProgress(undefined)
    try {
      const result = importing
        ? await importFile(
            target,
            selection!.ticket,
            { format, table: script ? undefined : first, mapping, skip, confirmed },
            setProgress,
          )
        : await exportFile(
            target,
            {
              format,
              tables: selected,
              limit: data ? limit : max,
              batch: sql && data ? batch : 1,
              ddl,
              data,
            },
            setProgress,
          )
      if (result) setReport(result)
    } catch (e) {
      setError(String(e))
      if (importing) {
        setSelection(undefined)
        setPreview(undefined)
      }
    } finally {
      if (importing) refresh()
      setBusy('')
      setProgress(undefined)
    }
  }

  function back() {
    setPreview(undefined)
    setSelection(undefined)
    setError('')
  }

  return (
    <Modal
      title="数据导入导出"
      wide
      close={() => {
        if (!busy) close()
      }}
    >
      <div className="io-wizard">
        <div className="io-context">
          <span>
            {connection} / {database || '默认库'}
          </span>
          <span>{demo ? '浏览器演示 · SQLite' : '本地文件'}</span>
        </div>
        <div className="io-steps">
          {['格式与范围', importing && !sql ? '预览与映射' : '预览与确认', '结果报告'].map((s, i) => (
            <span key={i} className={i === (report ? 2 : preview ? 1 : 0) ? 'current' : ''}>
              {i + 1}　{s}
            </span>
          ))}
        </div>
        {busy ? (
          <div role="status" className="io-progress">
            <h3>{busy}…</h3>
            <progress
              max={script ? file?.statements : !importing ? selected.length : undefined}
              value={
                progress &&
                (script ? progress.rows : !importing && selected.length > 1 ? progress.tables : undefined)
              }
            />
            {progress && (
              <p>
                {progress.table} · 已处理 {progress.rows.toLocaleString()} {unit}
              </p>
            )}
          </div>
        ) : report ? (
          <Result
            report={report}
            unit={unit}
            message={demo ? '已生成下载文件' : importing ? '导入完成' : '文件已保存'}
          />
        ) : !preview ? (
          <>
            <div className="io-switch">
              <button
                aria-pressed={!importing}
                onClick={() => {
                  setMode('export')
                  setError('')
                }}
              >
                <Download />
                导出数据
              </button>
              <button
                aria-pressed={importing}
                onClick={() => {
                  setMode('import')
                  setError('')
                }}
              >
                <Upload />
                导入数据
              </button>
            </div>
            <div className="io-fields">
              <label>
                文件格式
                <select
                  value={format}
                  onChange={(e) => {
                    setFormat(e.target.value as Format)
                    setError('')
                  }}
                >
                  {Object.entries(formats).map(([key, name]) => (
                    <option key={key} value={key}>
                      {name}
                    </option>
                  ))}
                </select>
              </label>
              {multi && (
                <label>
                  转储范围
                  <select value={range} onChange={(e) => setRange(e.target.value)}>
                    <option value="one">单表</option>
                    <option value="some">多表选择</option>
                    <option value="all">整库（全部普通表）</option>
                  </select>
                </label>
              )}
              {!script && (
                <label>
                  {importing ? '目标表' : multi && range !== 'one' ? '预览表' : '数据表'}
                  <select value={tables.indexOf(first)} onChange={(e) => setIndex(Number(e.target.value))}>
                    {!tables.length && <option>暂无普通表</option>}
                    {tables.map((t, i) =>
                      multi && range === 'some' && !picked.includes(i) ? null : (
                        <option key={i} value={i}>
                          {titleOf(t)}
                        </option>
                      ),
                    )}
                  </select>
                </label>
              )}
            </div>
            {multi && range === 'some' && (
              <div className="io-tables">
                {tables.map((t, i) => (
                  <label key={i}>
                    <input
                      type="checkbox"
                      checked={picked.includes(i)}
                      onChange={(e) =>
                        setPicked(e.target.checked ? [...picked, i] : picked.filter((n) => n !== i))
                      }
                    />
                    {titleOf(t)}
                  </label>
                ))}
              </div>
            )}
            {!importing && (
              <div className="io-fields">
                {sql && (
                  <label>
                    转储内容
                    <select value={contents} onChange={(e) => setContents(e.target.value)}>
                      <option value="both">建表结构和数据</option>
                      <option value="data">仅数据</option>
                      <option value="ddl">仅建表结构</option>
                    </select>
                  </label>
                )}
                {sql && data && (
                  <label>
                    每条 INSERT 行数
                    <input
                      type="number"
                      min="1"
                      max="1000"
                      value={batch || ''}
                      onChange={(e) => setBatch(Number(e.target.value))}
                    />
                  </label>
                )}
                {data && (
                  <label>
                    每表行数上限
                    <input
                      type="number"
                      min="1"
                      max={max}
                      value={limit || ''}
                      onChange={(e) => setLimit(Number(e.target.value))}
                    />
                  </label>
                )}
              </div>
            )}
            <div className="io-note">
              {importing ? (
                <>
                  {script
                    ? '仅执行可信的 UTF-8 脚本。先检查整份脚本，再确认执行。脚本自行管理事务。'
                    : format === 'xlsx'
                      ? '读取 sheet1，首行作为列名。公式仅读取缓存值。'
                      : format === 'json'
                        ? '支持同字段的扁平对象数组，以及包含 columns 和 rows 的 JSON。'
                        : '使用 UTF-8，首行作为列名。裸空字段为 NULL，双引号包裹的空字段为空串。'}
                  <p>
                    {demo
                      ? '演示模式仅预览，不写入数据库。最多 16 MiB。'
                      : '文件上限 ' +
                        (sql ? 32 : format === 'xlsx' ? 64 : 512) +
                        ' MiB。' +
                        (sql ? '' : '最多 100 万行，按事务导入。')}
                  </p>
                </>
              ) : (
                <>
                  已选 {selected.length} 张表。
                  {data && '每表最多 ' + max.toLocaleString() + ' 行，超限会在报告中提示。'}
                  {multi && data && <p>每条 INSERT 可写入 1 至 1,000 行。</p>}
                  {format === 'csv' && <p>CSV 保留原文。用电子表格打开不可信数据时，请按文本导入。</p>}
                </>
              )}
            </div>
            <input
              ref={input}
              type="file"
              hidden
              accept={'.' + format}
              onChange={(e) => {
                const f = e.target.files?.[0]
                e.target.value = ''
                if (f) void prepare(f)
              }}
            />
          </>
        ) : (
          <>
            <div className="io-caption">
              <strong>{selection?.name ?? titleOf(first)}</strong>
              <span>
                {formats[format]} ·{' '}
                {script
                  ? file?.statements + ' 条语句'
                  : importing
                    ? '写入 ' + titleOf(first)
                    : selected.length + ' 张表'}
              </span>
            </div>
            <p className="note">
              {!importing && selected.length > 1 ? '所选表样本 · ' : ''}
              {!importing && !data ? '前 5 列结构' : script ? '前 5 条语句' : '前 5 行数据'}
            </p>
            <PreviewGrid data={preview} />
            {file && !sql && (
              <>
                <Mapping file={file} columns={columns} mapping={mapping} setMapping={setMapping} />
                <label className="io-line">
                  遇到错误行
                  <select
                    value={skip ? 'skip' : 'abort'}
                    onChange={(e) => setSkip(e.target.value === 'skip')}
                  >
                    <option value="abort">中止并回滚全部记录</option>
                    <option value="skip">跳过并记录错误</option>
                  </select>
                </label>
                {(duplicate || !mapped.length) && (
                  <p className="error">{duplicate ? '目标列不能重复' : '请至少映射一个目标列'}</p>
                )}
                <p className="note">* 表示非空列。文件损坏、解析失败和系统错误始终中止。</p>
              </>
            )}
            {file && !!file.warnings.length && (
              <div className="io-warning">
                {script && (
                  <h3>
                    <TriangleAlert />
                    已拦截 {file.risks} 条风险语句{file.risks > 10 ? '（仅列出 10 条）' : ''}
                  </h3>
                )}
                {file.warnings.map((w) => (
                  <p key={w}>{w}</p>
                ))}
              </div>
            )}
            {script && <p className="note">请先审阅原文件。执行失败时将停止，之前的操作可能已提交。</p>}
            {script && !!file?.risks && !demo && (
              <label className="io-line">
                <input type="checkbox" checked={confirmed} onChange={(e) => setConfirmed(e.target.checked)} />
                我已审阅完整脚本，确认允许执行全部风险语句
              </label>
            )}
            {demoPreview && <p className="io-note">预览完成，演示模式不会写入数据库。</p>}
            {!importing && !demo && <p className="note">请另存为新文件，现有文件将保留。</p>}
          </>
        )}
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        {!busy && (
          <div className="io-actions">
            {!report && <button onClick={preview ? back : close}>{preview ? '上一步' : '取消'}</button>}
            {report || (preview && demoPreview) ? (
              <button className="primary" onClick={close}>
                完成
              </button>
            ) : !preview ? (
              <button className="primary" disabled={!valid} onClick={() => void prepare()}>
                {importing ? (
                  <>
                    <FolderOpen />
                    选择文件并预览
                  </>
                ) : (
                  <>
                    下一步
                    <ArrowRight />
                  </>
                )}
              </button>
            ) : (
              <button
                className={script && file?.risks ? 'destructive' : 'primary'}
                disabled={importing && (script ? !!file?.risks && !confirmed : !mapped.length || duplicate)}
                onClick={() => void run()}
              >
                {importing ? (
                  <>
                    <FileUp />
                    {sql ? '执行脚本' : '开始导入'}
                  </>
                ) : (
                  <>
                    <Download />
                    {demo ? '下载文件' : '选择位置并导出'}
                  </>
                )}
              </button>
            )}
          </div>
        )}
      </div>
    </Modal>
  )
}
