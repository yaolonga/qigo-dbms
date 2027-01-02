import { useLayoutEffect, useMemo, useRef, useState, type PointerEvent } from 'react'
import {
  ChevronLeft,
  ChevronRight,
  Download,
  Focus,
  LocateFixed,
  Minus,
  Network,
  Plus,
  RefreshCw,
  Search,
} from 'lucide-react'
import { titleOf, type Scope, type Relation } from './model'
import type { Catalog } from './Sidebar'
import { useColumns, useRelations } from './useRelations'
import {
  cardHeight,
  cardWidth as width,
  columnPage,
  headerHeight,
  inferKeys,
  layout,
  pageSize,
  rowHeight,
  tableId,
  type Columns,
  type Link,
  type Point,
} from './relations'
import './relations.css'

const empty: Columns = new Map()
const maxLinks = 200
const neighbors = (id: string, links: Link[]) =>
  new Set([
    id,
    ...links.filter((l) => l.from === id || l.to === id).map((l) => (l.from === id ? l.to : l.from)),
  ])
export function ErPanel({ target, catalog }: { target: Scope; catalog: Catalog }) {
  const { tables, links, loading, warning, refresh } = useRelations(target, catalog)
  const [schema, setSchema] = useState('')
  const [search, setSearch] = useState('')
  const [index, setIndex] = useState<number>()
  const [selected, select] = useState('')
  const [locate, setLocate] = useState<{ id: string }>()
  const [root, subgraph] = useState('')
  const [infer, setInfer] = useState(false)
  const all = useMemo(() => tables.filter((t) => !t.view), [tables])
  const schemas = useMemo(() => [...new Set(all.map((t) => t.schema).filter(Boolean))], [all])
  const filtered = useMemo(() => all.filter((t) => !schema || t.schema === schema), [all, schema])
  const matches = useMemo(
    () =>
      search.trim()
        ? filtered.filter((t) => titleOf(t).toLowerCase().includes(search.trim().toLowerCase()))
        : [],
    [filtered, search],
  )
  const list = useMemo(() => {
    if (!root) return filtered
    const ids = neighbors(root, links)
    return filtered.filter((t) => ids.has(tableId(t)) && tableId(t) !== root)
  }, [filtered, root, links])
  const anchor = root && filtered.find((t) => tableId(t) === root)
  const size = pageSize - (anchor ? 1 : 0)
  const last = Math.max(0, Math.ceil(list.length / size) - 1)
  const initial = target.table ? list.findIndex((t) => tableId(t) === tableId(target.table!)) : 0
  const page = Math.min(last, index ?? Math.max(0, Math.floor(initial / size)))
  const visible = useMemo(() => {
    const slice = list.slice(page * size, (page + 1) * size)
    return anchor ? [anchor, ...slice] : slice
  }, [list, anchor, page, size])
  const details = useColumns(target, visible)
  const columns = details?.columns ?? empty
  const graph = useMemo(() => {
    const ids = new Set(visible.map(tableId))
    const real = links.filter((l) => ids.has(l.from) && ids.has(l.to))
    const edges = infer
      ? [
          ...real,
          ...inferKeys(
            visible,
            columns,
            links.filter((l) => ids.has(l.from)),
          ),
        ]
      : real
    const foreign = new Set(
      links
        .filter((l) => ids.has(l.from))
        .flatMap((l) => l.pairs.map((p) => JSON.stringify([l.from, p.from]))),
    )
    return { edges: edges.slice(0, maxLinks), count: edges.length, real: real.length, foreign }
  }, [visible, links, infer, columns])
  function jump(t: Relation) {
    const id = tableId(t)
    subgraph('')
    setIndex(Math.floor(filtered.indexOf(t) / pageSize))
    select(id)
    setLocate({ id })
    setSearch('')
  }
  function turn(next: number) {
    setIndex(next)
    select(root)
    setLocate(undefined)
  }
  const busy = loading || !details
  return (
    <div className="rel-panel">
      <div className="rel-tools">
        <div className="er-search">
          <Search />
          <input
            type="search"
            aria-label="搜索定位表"
            placeholder="搜索定位表"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && matches.length)
                jump(matches.find((t) => t.name === search.trim()) ?? matches[0])
              if (e.key === 'Escape') setSearch('')
            }}
          />
          {search.trim() && (
            <div className="menu">
              {matches.slice(0, 20).map((t) => (
                <button key={tableId(t)} onClick={() => jump(t)}>
                  {titleOf(t)}
                </button>
              ))}
              {!matches.length && <small>没有匹配的表</small>}
            </div>
          )}
        </div>
        {!!schemas.length && (
          <select
            aria-label="选择模式"
            value={schema}
            onChange={(e) => {
              setSchema(e.target.value)
              subgraph('')
              setIndex(0)
              select('')
              setLocate(undefined)
            }}
          >
            <option value="">全部模式</option>
            {schemas.map((s) => (
              <option key={s}>{s}</option>
            ))}
          </select>
        )}
        <button
          className={root ? 'active' : ''}
          disabled={!root && !selected}
          title="选中表后显示直接相连的表，仅使用已声明外键"
          onClick={() => {
            subgraph(root ? '' : selected)
            setIndex(0)
            setLocate(undefined)
          }}
        >
          <Network />
          {root ? '返回全部表' : '仅看关联'}
        </button>
        <label title="当前页内按同名主键或 表名_id 推断，虚线表示候选关系">
          <input type="checkbox" checked={infer} onChange={(e) => setInfer(e.target.checked)} />
          推断关系
        </label>
        <span className="grow" />
        {last > 0 && (
          <>
            <button className="icon" title="上一页表" disabled={!page} onClick={() => turn(page - 1)}>
              <ChevronLeft />
            </button>
            <span>
              {page + 1} / {last + 1}
            </span>
            <button className="icon" title="下一页表" disabled={page === last} onClick={() => turn(page + 1)}>
              <ChevronRight />
            </button>
          </>
        )}
        <button
          className="icon"
          title="刷新关系"
          onClick={() => {
            select('')
            setLocate(undefined)
            subgraph('')
            void refresh()
          }}
        >
          <RefreshCw />
        </button>
      </div>
      {(warning || details?.error) && (
        <div role="alert" className="rel-warning">
          {warning || details?.error}
        </div>
      )}
      {busy || !visible.length ? (
        <div className="welcome note">{busy ? '正在读取表结构…' : '当前范围没有普通表'}</div>
      ) : (
        <Diagram
          tables={visible}
          columns={columns}
          links={graph.edges}
          foreign={graph.foreign}
          selected={selected}
          select={select}
          locate={locate}
        />
      )}
      <div className="er-info note">
        <strong>
          {visible.length} / {filtered.length} 张表
        </strong>
        <span>{graph.real} 条外键</span>
        {infer && <span style={{ color: 'var(--orange)' }}>虚线 · {graph.count - graph.real} 条推断</span>}
        {graph.count > maxLinks && <span>仅画前 {maxLinks} 条</span>}
        <span className="grow" />
        <span>PK 主键 · FK 外键</span>
        <span>单击高亮 · 滚轮缩放 · 拖动平移</span>
      </div>
    </div>
  )
}

type DiagramProps = {
  tables: Relation[]
  columns: Columns
  links: Link[]
  foreign: Set<string>
  selected: string
  select: (id: string) => void
  locate?: { id: string }
}
type View = Point & { scale: number }
// CJK glyphs take roughly two monospace cells. Keep complete labels in SVG titles.
function crop(s: string, budget: number) {
  let out = ''
  for (const c of s) {
    budget -= c.charCodeAt(0) > 255 ? 2 : 1
    if (budget < 0) return Array.from(out).slice(0, -1).join('') + '…'
    out += c
  }
  return out
}
function Diagram({ tables, columns, links, foreign, selected, select, locate }: DiagramProps) {
  const canvas = useRef<SVGSVGElement>(null)
  const [points, setPoints] = useState(() => layout(tables, columns, links))
  const [view, setView] = useState<View>({ x: 0, y: 0, scale: 1 })
  const [starts, setStarts] = useState(new Map<string, number>())
  const drag = useRef<{ id?: string; start: Point; origin: Point; pointer: number } | null>(null)
  const near = useMemo(() => neighbors(selected, links), [selected, links])
  const names = new Map(tables.map((t) => [tableId(t), titleOf(t)]))
  const height = (id: string) => cardHeight(columns.get(id) ?? [])
  function bounds(map: Map<string, Point>) {
    const items = [...map]
    const left = Math.min(...items.map(([, p]) => p.x)) - 40
    const top = Math.min(...items.map(([, p]) => p.y)) - 24
    return {
      x: left,
      y: top,
      w: Math.max(...items.map(([, p]) => p.x + width)) + 70 - left,
      h: Math.max(...items.map(([id, p]) => p.y + height(id))) + 24 - top,
    }
  }
  function fit(map = points) {
    const box = bounds(map),
      svg = canvas.current!
    if (!svg.clientWidth || !svg.clientHeight) return
    const scale = Math.min(1.2, svg.clientWidth / box.w, svg.clientHeight / box.h)
    setView({
      scale,
      x: svg.clientWidth / 2 - (box.x + box.w / 2) * scale,
      y: svg.clientHeight / 2 - (box.y + box.h / 2) * scale,
    })
  }
  useLayoutEffect(() => {
    fit()
    const svg = canvas.current!
    const observer = new ResizeObserver(() => {
      if (svg.clientWidth && svg.clientHeight && !locate) fit()
    })
    observer.observe(svg)
    return () => observer.disconnect()
  }, [tables, columns, locate])
  useLayoutEffect(() => {
    const pos = locate && points.get(locate.id)
    if (!pos || !locate) return
    const svg = canvas.current!
    setView({
      x: svg.clientWidth / 2 - pos.x - width / 2,
      y: svg.clientHeight / 2 - pos.y - height(locate.id) / 2,
      scale: 1,
    })
  }, [locate])
  function zoom(factor: number, x = canvas.current!.clientWidth / 2, y = canvas.current!.clientHeight / 2) {
    setView((v) => {
      const scale = Math.max(0.07, Math.min(3, v.scale * factor))
      return { scale, x: x - ((x - v.x) * scale) / v.scale, y: y - ((y - v.y) * scale) / v.scale }
    })
  }
  function down(e: PointerEvent<SVGSVGElement>) {
    if (e.button !== 0) return
    const id = (e.target as Element).closest('[data-table]')?.getAttribute('data-table') ?? undefined
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = {
      pointer: e.pointerId,
      id,
      start: { x: e.clientX, y: e.clientY },
      origin: id ? points.get(id)! : view,
    }
    select(id ?? '')
  }
  function move(e: PointerEvent<SVGSVGElement>) {
    if (drag.current?.pointer !== e.pointerId) return
    const { start, origin, id } = drag.current
    const dx = e.clientX - start.x,
      dy = e.clientY - start.y
    if (id)
      setPoints((m) => new Map(m).set(id, { x: origin.x + dx / view.scale, y: origin.y + dy / view.scale }))
    else setView((v) => ({ ...v, x: origin.x + dx, y: origin.y + dy }))
  }
  function download() {
    const svg = canvas.current!,
      exportSvg = svg.cloneNode(true) as SVGSVGElement
    const { x, y, w, h } = bounds(points)
    exportSvg.setAttribute('viewBox', [x, y, w, h].join(' '))
    exportSvg.setAttribute('width', String(w))
    exportSvg.setAttribute('height', String(h))
    exportSvg.firstElementChild!.removeAttribute('transform')
    const css = getComputedStyle(svg)
    for (const name of [
      'base',
      'panel',
      'head',
      'selected',
      'border',
      'line',
      'accent',
      'text',
      'sub',
      'orange',
      'green',
      'bright',
      'violet',
      'mono',
    ])
      exportSvg.style.setProperty('--' + name, css.getPropertyValue('--' + name))
    exportSvg.style.background = 'var(--base)'
    exportSvg.style.fontFamily = css.fontFamily
    const a = document.createElement('a')
    a.href = URL.createObjectURL(
      new Blob([new XMLSerializer().serializeToString(exportSvg)], { type: 'image/svg+xml' }),
    )
    a.download = 'ER.svg'
    a.click()
    setTimeout(() => URL.revokeObjectURL(a.href), 10000)
  }
  function port(id: string, name: string) {
    const cols = columns.get(id) ?? []
    const offset = cols.findIndex((c) => c.name === name) - (starts.get(id) ?? 0)
    return (
      points.get(id)!.y +
      (offset < 0 || offset >= columnPage ? headerHeight / 2 : headerHeight + 5 + rowHeight * (offset + 0.5))
    )
  }
  return (
    <div className="er-board">
      <svg
        className="er-canvas"
        ref={canvas}
        aria-label="实体关系图"
        onPointerDown={down}
        onPointerMove={move}
        onLostPointerCapture={() => {
          drag.current = null
        }}
        onWheel={(e) => {
          const box = e.currentTarget.getBoundingClientRect()
          zoom(Math.exp(-e.deltaY * 0.0015), e.clientX - box.left, e.clientY - box.top)
        }}
      >
        <g transform={`translate(${view.x} ${view.y}) scale(${view.scale})`} fontSize="13">
          {links.map(({ from, to, pairs, inferred, unique: indexed }, i) => {
            const a = points.get(from)!,
              b = points.get(to)!
            const left = a.x > b.x,
              same = Math.abs(a.x - b.x) < width
            const x = a.x + (same || !left ? width : 0),
              end = b.x + (same || left ? width : 0)
            const y = port(from, pairs[0].from),
              dest = port(to, pairs[0].to)
            const bend = same ? Math.max(x, end) + 65 : (x + end) / 2
            const active = selected === from || selected === to
            const color = inferred ? 'var(--orange)' : active ? 'var(--green)' : 'var(--accent)'
            const keys = columns.get(from)?.filter((c) => c.pk) ?? []
            const unique =
              indexed || (keys.length > 0 && keys.every((c) => pairs.some((p) => p.from === c.name)))
            const label =
              (inferred ? '推断 · ' : '') +
              names.get(from) +
              ' → ' +
              names.get(to) +
              ' · ' +
              pairs.map((p) => p.from + ' = ' + p.to).join('、')
            return (
              <g key={i} className="er-edge" opacity={selected && !active ? 0.16 : 1} fill={color}>
                <title>{label}</title>
                <path
                  d={`M${x} ${y} C${bend} ${y} ${bend} ${dest} ${end} ${dest}`}
                  stroke={color}
                  strokeWidth={active ? 2.6 : 1.6}
                  fill="none"
                  strokeDasharray={inferred ? '6 4' : undefined}
                />
                <g
                  textAnchor="middle"
                  fontWeight="700"
                  stroke="var(--base)"
                  strokeWidth="4"
                  paintOrder="stroke"
                >
                  <text x={x + (same || !left ? 13 : -13)} y={y + 4}>
                    {unique ? '1' : 'N'}
                  </text>
                  <text x={end + (same || left ? 13 : -13)} y={dest + 4}>
                    1
                  </text>
                  {inferred && (
                    <text x={bend} y={(y + dest) / 2}>
                      推断
                    </text>
                  )}
                </g>
              </g>
            )
          })}
          {tables.map((table) => {
            const id = tableId(table),
              pos = points.get(id)!,
              cols = columns.get(id) ?? [],
              start = starts.get(id) ?? 0
            const active = selected === id,
              highlight = !!selected && near.has(id)
            return (
              <g
                key={id}
                data-table={id}
                className="er-node"
                role="button"
                aria-label={titleOf(table)}
                aria-pressed={active}
                tabIndex={0}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') select(id)
                }}
                transform={`translate(${pos.x} ${pos.y})`}
                opacity={!selected || highlight ? 1 : 0.42}
              >
                <rect
                  width={width}
                  height={height(id)}
                  rx="8"
                  fill="var(--panel)"
                  stroke={active ? 'var(--green)' : highlight ? 'var(--accent)' : 'var(--border)'}
                  strokeWidth={highlight ? 2.5 : 1.4}
                />
                <path
                  fill={active ? 'var(--selected)' : 'var(--head)'}
                  d={`M1 8Q1 1 8 1 H${width - 8}Q${width - 1} 1 ${width - 1} 8 V35 H1Z`}
                />
                <rect
                  x="12"
                  y="11"
                  width="4"
                  height="14"
                  rx="2"
                  fill={active ? 'var(--green)' : 'var(--accent)'}
                />
                <text x="24" y="23" fontSize="14" fontWeight="600" fill="var(--bright)">
                  <title>{titleOf(table)}</title>
                  {crop(titleOf(table), 23)}
                </text>
                <text x={width - 12} y="23" textAnchor="end" fill="var(--sub)">
                  {cols.length}
                </text>
                {!cols.length && (
                  <text x="12" y="58" fill="var(--sub)">
                    无可见列
                  </text>
                )}
                {cols.slice(start, start + columnPage).map((c, i) => {
                  const fk = foreign.has(JSON.stringify([id, c.name]))
                  return (
                    <g
                      key={c.name}
                      transform={`translate(0 ${headerHeight + 5 + i * rowHeight})`}
                      fontFamily="var(--mono)"
                    >
                      <title>
                        {c.name} · {c.dataType}
                        {c.nullable ? ' · 可空' : ''}
                      </title>
                      <text
                        x="10"
                        y="16"
                        fontSize="11"
                        fontWeight="bold"
                        fill={c.pk ? 'var(--orange)' : 'var(--green)'}
                      >
                        {c.pk ? (fk ? 'P/F' : 'PK') : fk ? 'FK' : ''}
                      </text>
                      <text x="38" y="16" fill="var(--text)">
                        {crop(c.name, 13)}
                      </text>
                      <text x={width - 12} y="16" textAnchor="end" fill="var(--sub)" fontSize="11">
                        {crop(c.dataType, 13)}
                      </text>
                    </g>
                  )
                })}
                {cols.length > columnPage && (
                  <text
                    x="12"
                    y={height(id) - 11}
                    fill="var(--accent)"
                    style={{ cursor: 'pointer' }}
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={() =>
                      setStarts(
                        new Map(starts).set(id, start + columnPage >= cols.length ? 0 : start + columnPage),
                      )
                    }
                  >
                    {start + 1}–{Math.min(cols.length, start + columnPage)} / {cols.length}　下一组列 ›
                  </text>
                )}
              </g>
            )
          })}
        </g>
      </svg>
      <div className="er-actions">
        <button className="icon" title="缩小" onClick={() => zoom(0.8)}>
          <Minus />
        </button>
        <button title="原始大小" onClick={() => zoom(1 / view.scale)}>
          {Math.round(view.scale * 100)}%
        </button>
        <button className="icon" title="放大" onClick={() => zoom(1.25)}>
          <Plus />
        </button>
        <span className="divider" />
        <button title="适应窗口" className="icon" onClick={() => fit()}>
          <Focus />
        </button>
        <button
          title="自动布局"
          onClick={() => {
            const next = layout(tables, columns, links)
            setPoints(next)
            fit(next)
          }}
        >
          <LocateFixed />
          布局
        </button>
        <button title="导出当前页 SVG" onClick={download}>
          <Download />
          SVG
        </button>
      </div>
    </div>
  )
}
