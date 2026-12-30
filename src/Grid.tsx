import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from 'react'
import {
  ArrowDown,
  ArrowUp,
  ChartColumn,
  ChevronsUpDown,
  ChevronLeft,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
  ChevronDown,
  CircleCheck,
  Clock3,
  Copy,
  Download,
  Filter,
  Hash,
  KeyRound,
  Maximize,
  MessageSquareText,
  Minimize,
  RefreshCw,
  Search,
  Table2,
  X,
} from 'lucide-react'
import { demo, request } from './api'
import { cellText, columnStats, rowToJson, rowToTsv } from './gridStats'
import {
  type Cell,
  type Column,
  type Edit,
  type Grid,
  type Relation,
  type Structure,
  type Target,
} from './model'
import { Modal } from './ui'
import { moveCell, ROW_HEIGHT, virtualWindow } from './virtualGrid'

type TableTarget = Target & { table: Relation }
const statuses: Record<string, string> = { 已完成: 'green', 配送中: 'blue', 待付款: 'orange', 已取消: 'gray' }
function cellType(grid: Grid, i: number) {
  const name = grid.columns[i]
  const type = grid.structure?.columns.find((c) => c.name === name)?.dataType || ''
  const value = grid.rows.find((r) => r[i] != null)?.[i] || ''
  if (/date|time/i.test(type) || /^\d{4}-\d{2}-\d{2}/.test(value)) return 'date'
  if (/int|decimal|real|numeric|double|float/i.test(type) || (!type && /^-?\d+(\.\d+)?$/.test(value)))
    return 'number'
  return 'text'
}
function renderValue(v: Cell, name: string) {
  if (v === null) return <em>NULL</em>
  if (name === 'status' && Object.hasOwn(statuses, v))
    return <span className={'status ' + statuses[v]}>{v}</span>
  if (demo && name === 'amount' && /^-?\d{1,12}(\.\d{1,2})?$/.test(v)) return Number(v).toFixed(2)
  return v
}

function csv(grid: Grid, rows: Cell[][]) {
  const field = (value: Cell) => {
    const v = value ?? ''
    const safe = /^[=+@\t\r-]/.test(v) && !/^[-+]?\d+(\.\d+)?$/.test(v) ? "'" + v : v
    return '"' + safe.replaceAll('"', '""') + '"'
  }
  const data = [grid.columns, ...rows].map((row) => row.map(field).join(',')).join('\r\n')
  const link = document.createElement('a')
  link.href = URL.createObjectURL(new Blob(['\uFEFF', data], { type: 'text/csv;charset=utf-8' }))
  link.download = 'qigo-result.csv'
  link.click()
  setTimeout(() => URL.revokeObjectURL(link.href), 1000)
}

function EditDialog({
  col,
  target,
  edit,
  close,
  reload,
}: {
  col: Column
  target: TableTarget
  edit: Edit
  close: () => void
  reload: () => void
}) {
  const [value, setValue] = useState(edit.value ?? '')
  const [isNull, setNull] = useState(edit.value === null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const next = isNull ? null : value
  return (
    <Modal
      title="编辑单元格"
      close={() => {
        if (!busy) close()
      }}
    >
      <form
        onSubmit={async (e) => {
          e.preventDefault()
          setBusy(true)
          try {
            await request(target, { kind: 'update', table: target.table, edit: { ...edit, value: next } })
            close()
            reload()
          } catch (e) {
            setError(String(e))
          } finally {
            setBusy(false)
          }
        }}
      >
        <p className="note">
          {target.table.name} ·{' '}
          {Object.entries(edit.keys)
            .map(([k, v]) => k + ' = ' + v)
            .join('，')}
        </p>
        <label>
          {col.name} · {col.dataType}
          <textarea autoFocus disabled={isNull} value={value} onChange={(e) => setValue(e.target.value)} />
        </label>
        {col.nullable && (
          <label className="check">
            <input type="checkbox" checked={isNull} onChange={(e) => setNull(e.target.checked)} />
            设为 NULL
          </label>
        )}
        {error && <p className="error">{error}</p>}
        <div className="actions">
          <button type="button" className="secondary" disabled={busy} onClick={close}>
            取消
          </button>
          <button className="primary" disabled={busy || edit.value === next}>
            确认更新
          </button>
        </div>
      </form>
    </Modal>
  )
}

function measure(view: HTMLDivElement) {
  const row = view.querySelector<HTMLTableRowElement>('tbody tr:not([aria-hidden])')
  const header = view.querySelector('thead')?.offsetHeight ?? 0
  return { height: row?.offsetHeight || ROW_HEIGHT, viewport: Math.max(0, view.clientHeight - header) }
}

function useRowWindow(scroll: RefObject<HTMLDivElement | null>, rows: Cell[][], virtual: boolean) {
  const [range, setRange] = useState(() => virtualWindow(0, 0, ROW_HEIGHT, rows.length))
  useLayoutEffect(() => {
    const view = scroll.current
    if (!view || !virtual) return
    let metrics = measure(view)
    const update = () => {
      const { height, viewport } = metrics
      const next = virtualWindow(view.scrollTop, viewport, height, rows.length)
      // A top spacer counts as one tr. Keep the existing nth-child stripes aligned.
      if (next.start > 0 && next.start % 2 === 0) {
        next.start--
        next.top -= height
      }
      setRange((prev) =>
        prev.start === next.start &&
        prev.end === next.end &&
        prev.top === next.top &&
        prev.bottom === next.bottom
          ? prev
          : next,
      )
    }
    update()
    const observer = new ResizeObserver(() => {
      metrics = measure(view)
      update()
    })
    observer.observe(view)
    observer.observe(view.querySelector('table')!)
    view.addEventListener('scroll', update)
    return () => {
      observer.disconnect()
      view.removeEventListener('scroll', update)
    }
  }, [scroll, virtual, rows])
  return virtual ? range : { start: 0, end: rows.length, top: 0, bottom: 0 }
}

function Spacer({ height, columns }: { height: number; columns: number }) {
  return (
    <tr aria-hidden="true">
      <td colSpan={columns + 1} style={{ height, padding: 0, border: 0 }} />
    </tr>
  )
}

function ColumnSummary({
  rows,
  column,
  name,
  scope,
}: {
  rows: Cell[][]
  column: number
  name: string
  scope: string
}) {
  const [open, setOpen] = useState(false)
  // Vertical navigation and changes to the virtual window keep the same data and column.
  const stats = useMemo(() => columnStats(rows, column), [rows, column])
  const { average } = stats
  const metrics = [
    [scope, stats.rowCount + ' 行'],
    ['NULL', stats.nullCount],
    ['数值', stats.numericCount],
    ['最小', stats.min ?? '—'],
    ['最大', stats.max ?? '—'],
    [
      '平均',
      average !== null && !Number.isInteger(average) ? Number(average.toPrecision(15)) : (average ?? '—'),
    ],
    ['最长', stats.maxLength + ' 字符'],
  ] as const
  const label = '第 ' + (column + 1) + ' 列' + (name ? ' · ' + name : '')
  const summary = metrics.map(([key, value]) => key + ' ' + value).join('　')
  return (
    <>
      <button
        className="note"
        style={{ flexShrink: 1, paddingInline: 4 }}
        title={label + '\n' + summary}
        aria-label="查看列统计"
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
      >
        <ChartColumn className="numeric" />
        <span className="col-name" style={{ maxWidth: 'none' }}>
          列统计 · {name || label}　{summary}
        </span>
      </button>
      {open && (
        <Modal title="列统计" close={() => setOpen(false)}>
          <div className="guide" style={{ overflowWrap: 'anywhere', userSelect: 'text' }}>
            <h3>{label}</h3>
            {metrics.map(([key, value]) => (
              <div className="pair" key={key}>
                <span className="grow">{key}</span>
                <strong>{value}</strong>
              </div>
            ))}
            <small>数值按双精度浮点数近似统计。长度按原始文本的 Unicode 码点计算。</small>
          </div>
        </Modal>
      )}
    </>
  )
}

type Props = {
  grid: Grid
  ms: number
  table?: TableTarget
  reload?: () => void
  page: number
  size: number
  paginate: (page: number, size: number) => void
  maximize?: () => void
  full?: boolean
}
export function DataGrid({ grid, table, reload, page, size, paginate, ms, maximize, full }: Props) {
  const [focus, setFocus] = useState<[number, number]>()
  const [filter, showFilter] = useState(false)
  const [term, search] = useState('')
  const [sort, order] = useState<{ index: number; asc: boolean }>()
  // The dialog owns a snapshot of the record keys and draft, independent of mounted rows.
  const [editing, setEdit] = useState<{ edit: Edit; col: Column }>()
  const [notice, notify] = useState('')
  const [messages, showMessages] = useState(false)
  const scroll = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    scroll.current?.scrollTo(0, 0)
    setFocus(undefined)
  }, [page, size, term, sort, grid])
  useEffect(() => {
    if (notice) {
      const id = setTimeout(() => notify(''), 3200)
      return () => clearTimeout(id)
    }
  }, [notice])
  const cols = grid.structure?.columns
  const keys = cols?.filter((c) => c.pk) ?? []
  const editable =
    table &&
    !table.table.view &&
    keys.length > 0 &&
    !keys.some((k) => k.readOnly || !grid.columns.includes(k.name))
  const types = useMemo(() => grid.columns.map((_, i) => cellType(grid, i)), [grid])
  const raw = useMemo(() => {
    const needle = term.toLowerCase()
    const data = needle
      ? grid.rows.filter((row) => row.some((v) => v?.toLowerCase().includes(needle)))
      : grid.rows
    if (!sort) return data
    return [...data].sort((a, b) => {
      const x = a[sort.index] ?? '',
        y = b[sort.index] ?? ''
      const bothIntegers = /^-?\d+$/.test(x) && /^-?\d+$/.test(y)
      const diff =
        types[sort.index] !== 'number'
          ? x.localeCompare(y, 'zh-CN')
          : bothIntegers
            ? Number(BigInt(x) - BigInt(y))
            : Number(x) - Number(y)
      return diff * (sort.asc ? 1 : -1)
    })
  }, [grid, term, sort, types])
  const total = grid.total ?? raw.length
  const pages = Math.max(1, Math.ceil(total / size))
  // Query results are paged locally. A table grid already contains just one server page.
  const rows = useMemo(
    () => (table ? raw : raw.slice((page - 1) * size, page * size)),
    [table, raw, page, size],
  )
  const virtual = raw.length > 200 && !messages && rows.length > 0 && grid.columns.length > 0
  const { start, end, top, bottom } = useRowWindow(scroll, rows, virtual)
  const visible = virtual ? rows.slice(start, end) : rows
  const focusedRow = focus && rows[focus[0]]

  function begin(row: Cell[], index: number) {
    if (!table) {
      notify('查询结果只读，请在表数据标签中编辑')
      return
    }
    const name = grid.columns[index]
    const col = cols?.find((c) => c.name === name)
    if (!editable || !col || col.pk || col.readOnly) {
      notify('该单元格只读')
      return
    }
    const values: [string, string][] = []
    for (const k of keys) {
      const value = row[grid.columns.indexOf(k.name)]
      if (value == null) {
        notify('主键值为空，无法定位记录')
        return
      }
      values.push([k.name, value])
    }
    setEdit({ col, edit: { keys: Object.fromEntries(values), column: name, value: row[index] } })
  }
  async function copy(format: 'cell' | 'TSV' | 'JSON' = 'cell') {
    if (!focus || !focusedRow) return
    try {
      const text =
        format === 'cell'
          ? cellText(focusedRow[focus[1]])
          : format === 'TSV'
            ? rowToTsv(focusedRow)
            : rowToJson(grid.columns, focusedRow)
      await navigator.clipboard.writeText(text)
      notify(format === 'cell' ? '已复制单元格' : '已复制整行（' + format + '）')
    } catch {
      notify('剪贴板不可用，可直接选择文字复制')
    }
  }
  function handleKey(e: KeyboardEvent<HTMLDivElement>) {
    const view = e.currentTarget
    if (e.target !== view || e.altKey || e.shiftKey) return
    const control = e.ctrlKey || e.metaKey
    if (focus && control && e.key === 'c' && !window.getSelection()?.toString()) {
      e.preventDefault()
      copy()
      return
    }
    if (focus && !control && (e.key === 'Enter' || e.key === 'F2')) {
      e.preventDefault()
      begin(rows[focus[0]], focus[1])
      return
    }

    const { height, viewport } = measure(view)
    const step = Math.max(1, Math.floor(viewport / height))
    const next = moveCell(focus, e.key, control, rows.length, grid.columns.length, step)
    if (!next) return
    e.preventDefault()
    setFocus(next)
    const y = next[0] * height
    if (y < view.scrollTop) view.scrollTop = y
    else if (y + height > view.scrollTop + viewport) view.scrollTop = y + height - viewport
    const cell = view.querySelectorAll('th')[next[1] + 1].getBoundingClientRect()
    const left = view.getBoundingClientRect().left
    if (cell.left < left) view.scrollLeft += cell.left - left
    else if (cell.right > left + view.clientWidth) view.scrollLeft += cell.right - left - view.clientWidth
  }

  const hasColumns = grid.columns.length > 0
  const description = hasColumns ? '返回 ' + grid.rows.length + ' 行' : '影响 ' + (grid.affected ?? 0) + ' 行'
  const count = !table && grid.truncated ? '仅显示前 1,000 行' : '共 ' + total + ' 行'
  return (
    <div className="results">
      <div className="result-tools">
        {table ? (
          <>
            <button onClick={reload}>
              <RefreshCw />
              刷新
            </button>
            <span className="note" style={{ whiteSpace: 'nowrap' }}>
              {editable ? '双击单元格编辑' : '只读 · 视图或无可用主键'}
            </span>
          </>
        ) : (
          <>
            <button className={'result-tab ' + (!messages ? 'on' : '')} onClick={() => showMessages(false)}>
              <Table2 />
              查询结果
            </button>
            <button className={'result-tab ' + (messages ? 'on' : '')} onClick={() => showMessages(true)}>
              <MessageSquareText />
              消息
            </button>
          </>
        )}
        {focus && focusedRow && !messages && (
          <ColumnSummary
            rows={raw}
            column={focus[1]}
            name={grid.columns[focus[1]]}
            scope={(table ? '当前页' : '已加载') + (term ? ' · 筛选后' : '')}
          />
        )}
        <span className="grow" />
        {hasColumns && !messages && (
          <>
            {filter ? (
              <div className="search inline">
                <Search />
                <input
                  autoFocus
                  placeholder={table ? '筛选当前页' : '筛选查询结果'}
                  value={term}
                  onChange={(e) => {
                    search(e.target.value)
                    if (!table) paginate(1, size)
                  }}
                />
                <button
                  className="icon"
                  onClick={() => {
                    showFilter(false)
                    search('')
                  }}
                >
                  <X />
                </button>
              </div>
            ) : (
              <button onClick={() => showFilter(true)}>
                <Filter />
                筛选
              </button>
            )}
            <button title={table ? '导出当前页 CSV' : '导出已加载结果 CSV'} onClick={() => csv(grid, raw)}>
              <Download />
              导出
            </button>
          </>
        )}
        {maximize && (
          <>
            <span className="divider" />
            <button className="icon" title={full ? '还原编辑器' : '最大化结果'} onClick={maximize}>
              {full ? <Minimize /> : <Maximize />}
            </button>
          </>
        )}
      </div>
      {messages || !hasColumns ? (
        <div className="query-note">
          <CircleCheck /> 执行成功，{description}，耗时 {ms} ms{grid.truncated ? '（仅显示前 1,000 行）' : ''}
        </div>
      ) : (
        <>
          <div
            className="grid-scroll"
            ref={scroll}
            tabIndex={0}
            style={virtual ? { overflowAnchor: 'none' } : undefined}
            onKeyDown={handleKey}
          >
            <table
              className="sheet"
              aria-rowcount={virtual ? rows.length + 1 : undefined}
              // Keep column positions stable as the widest value moves in and out of the DOM.
              style={virtual ? { tableLayout: 'fixed', minWidth: 45 + 150 * grid.columns.length } : undefined}
            >
              <thead>
                <tr>
                  <th className="gutter">#</th>
                  {grid.columns.map((name, i) => {
                    const key = cols?.some((c) => c.name === name && c.pk)
                    return (
                      <th key={i}>
                        <button
                          title={table ? '当前页排序' : '排序'}
                          onClick={() => {
                            order(
                              sort?.index === i && !sort.asc
                                ? undefined
                                : { index: i, asc: sort?.index !== i },
                            )
                            if (!table) paginate(1, size)
                          }}
                        >
                          {key ? (
                            <KeyRound className="gold" />
                          ) : types[i] === 'number' ? (
                            <Hash className="numeric" />
                          ) : types[i] === 'date' ? (
                            <Clock3 className="date" />
                          ) : (
                            <b className="type">
                              A<span>z</span>
                            </b>
                          )}
                          <span className="col-name">{name}</span>
                          {sort?.index === i ? (
                            sort.asc ? (
                              <ArrowUp className="sorted" />
                            ) : (
                              <ArrowDown className="sorted" />
                            )
                          ) : (
                            <ChevronsUpDown className="sort" />
                          )}
                        </button>
                      </th>
                    )
                  })}
                </tr>
              </thead>
              <tbody>
                {top > 0 && <Spacer height={top} columns={grid.columns.length} />}
                {visible.map((row, offset) => {
                  const i = start + offset
                  return (
                    <tr
                      key={i}
                      aria-rowindex={virtual ? i + 2 : undefined}
                      className={focus?.[0] === i ? 'selected' : ''}
                    >
                      <td className="gutter">{(page - 1) * size + i + 1}</td>
                      {row.map((v, j) => (
                        <td
                          key={j}
                          title={cellText(v)}
                          className={types[j] + (focus?.[0] === i && focus[1] === j ? ' focused' : '')}
                          onClick={() => setFocus([i, j])}
                          onDoubleClick={() => begin(row, j)}
                        >
                          {renderValue(v, grid.columns[j])}
                        </td>
                      ))}
                    </tr>
                  )
                })}
                {bottom > 0 && <Spacer height={bottom} columns={grid.columns.length} />}
              </tbody>
            </table>
            {!rows.length && <div className="empty">暂无数据</div>}
          </div>
          <div className="pager">
            <CircleCheck className="ok" />
            <span className="col-name" title={count}>
              {count}
            </span>
            <span className="pair" style={{ gap: 4, overflow: 'hidden' }} title={ms + ' ms'}>
              <span className="divider" />
              <Clock3 />
              <span className="col-name">{ms} ms</span>
            </span>
            {focusedRow && (
              <div className="pair" style={{ gap: 2, flexShrink: 0 }}>
                <button title="复制单元格" className="icon" onClick={() => copy()}>
                  <Copy />
                </button>
                {(['TSV', 'JSON'] as const).map((format) => (
                  <button
                    key={format}
                    title={'复制整行 ' + format}
                    aria-label={'复制整行 ' + format}
                    style={{ paddingInline: 5 }}
                    onClick={() => copy(format)}
                  >
                    整行 {format}
                  </button>
                ))}
              </div>
            )}
            <span className="grow" />
            <div className="size">
              <select
                aria-label="每页行数"
                value={size}
                onChange={(e) => paginate(1, Number(e.target.value))}
              >
                {[10, 20, 50, 100, 200].map((n) => (
                  <option key={n} value={n}>
                    {n} 行 / 页
                  </option>
                ))}
              </select>
              <ChevronDown />
            </div>
            <button className="icon" title="第一页" disabled={page <= 1} onClick={() => paginate(1, size)}>
              <ChevronsLeft />
            </button>
            <button
              className="icon"
              title="上一页"
              disabled={page <= 1}
              onClick={() => paginate(page - 1, size)}
            >
              <ChevronLeft />
            </button>
            <strong>{page}</strong>
            <span>/ {pages}</span>
            <button
              className="icon"
              title="下一页"
              disabled={page >= pages}
              onClick={() => paginate(page + 1, size)}
            >
              <ChevronRight />
            </button>
            <button
              className="icon"
              title="最后一页"
              disabled={page >= pages}
              onClick={() => paginate(pages, size)}
            >
              <ChevronsRight />
            </button>
          </div>
        </>
      )}
      {notice && (
        <div className="toast" role="status">
          {notice}
        </div>
      )}
      {editing && table && reload && (
        <EditDialog {...editing} target={table} close={() => setEdit(undefined)} reload={reload} />
      )}
    </div>
  )
}

export function StructureView({ data }: { data: Structure }) {
  return (
    <div className="structure">
      <h3>
        列 <small>{data.columns.length}</small>
      </h3>
      <table>
        <thead>
          <tr>
            <th>字段名</th>
            <th>类型</th>
            <th>可为空</th>
            <th>主键顺序</th>
            <th>编辑</th>
          </tr>
        </thead>
        <tbody>
          {data.columns.map((c) => (
            <tr key={c.name}>
              <td>
                {c.pk ? <KeyRound className="gold" /> : null}
                {c.name}
              </td>
              <td>{c.dataType || '—'}</td>
              <td>{c.nullable ? '是' : '否'}</td>
              <td>{c.pk || '—'}</td>
              <td>{c.readOnly || c.pk || !data.columns.some((k) => k.pk) ? '只读' : '可编辑'}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <h3>
        索引 <small>{data.indexes.length}</small>
      </h3>
      {data.indexes.length ? (
        <table>
          <thead>
            <tr>
              <th>名称</th>
              <th>唯一</th>
              <th>字段 / 定义</th>
            </tr>
          </thead>
          <tbody>
            {data.indexes.map((i) => (
              <tr key={i.name}>
                <td>{i.name}</td>
                <td>{i.unique ? '是' : '否'}</td>
                <td>{i.definition}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p className="note">暂无独立索引</p>
      )}
    </div>
  )
}
