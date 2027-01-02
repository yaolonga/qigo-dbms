import { useEffect, useRef, useState } from 'react'
import { Braces, ChevronLeft, ChevronRight, Database, Play, RefreshCw, Table2 } from 'lucide-react'
import { demo, mongoRequest } from './api'
import {
  dbKey,
  type MongoIndex,
  type MongoPage,
  type MongoQuery,
  type MongoStats,
  type Scope,
  type Target,
} from './model'
import { aggregateQuery, bytesText, findQuery } from './mongo'
import type { Catalog } from './Sidebar'

type Props = { target: Scope; catalog: Catalog; select: (scope: Scope) => void }
const number = (value: number | null) => value?.toLocaleString('zh-CN') ?? '—'

export function MongoPanel({ target, catalog, select }: Props) {
  const { id, database, table } = target
  const key = database ? dbKey(target) : id
  const collections = catalog.tables[key]
  const names = catalog.dbs[id]
  const load = () => catalog.load(target, !!database)
  useEffect(() => {
    if (!table && !(database ? collections : names) && !catalog.busy[key] && !catalog.errors[key]) load()
  }, [id, database, table])
  if (table) return <Collection target={target} collection={table.name} />
  return (
    <div className="table-panel mongo-panel">
      <div className="table-tools">
        <Database />
        <b>{database ? database + ' · 集合' : 'MongoDB 数据库'}</b>
        <span className="note">只读</span>
        <span className="grow" />
        <button onClick={load} disabled={catalog.busy[key]}>
          <RefreshCw />
          刷新
        </button>
      </div>
      {catalog.errors[key] ? (
        <div className="error-panel" role="alert">
          {catalog.errors[key]}
        </div>
      ) : catalog.busy[key] ? (
        <div className="empty">正在加载…</div>
      ) : (
        <div className="grid-scroll">
          {database ? (
            <>
              <table>
                <thead>
                  <tr>
                    <th>集合名称</th>
                    <th>文档数</th>
                    <th>数据大小</th>
                    <th>存储大小</th>
                    <th>索引数</th>
                  </tr>
                </thead>
                <tbody>
                  {collections?.map((item) => (
                    <tr key={item.name}>
                      <td>
                        <button className="mongo-link" onClick={() => select({ id, database, table: item })}>
                          <Braces />
                          {item.name}
                        </button>
                      </td>
                      <td>{number(item.stats?.count ?? null)}</td>
                      <td>{bytesText(item.stats?.size ?? null)}</td>
                      <td>{bytesText(item.stats?.storage ?? null)}</td>
                      <td>{number(item.stats?.indexes ?? null)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
              <p className="note">
                {collections?.length
                  ? '打开集合查看文档、索引和统计。「—」表示未取得统计值。'
                  : '暂无可用集合'}
              </p>
            </>
          ) : names?.length ? (
            names.map((name) => (
              <button className="mongo-link" key={name} onClick={() => select({ id, database: name })}>
                <Database />
                {name}
              </button>
            ))
          ) : (
            <div className="empty">暂无可访问的数据库</div>
          )}
        </div>
      )}
    </div>
  )
}

const views = { find: '文档', aggregate: '聚合', indexes: '索引', stats: '统计' }
type View = keyof typeof views
type CollectionProps = { target: Target; collection: string }

function Collection({ target, collection }: CollectionProps) {
  const [mode, setMode] = useState<View>('find')
  const [filter, setFilter] = useState('{}')
  const [sort, setSort] = useState('')
  const [projection, setProjection] = useState('')
  const [pipeline, setPipeline] = useState('[]')
  const [tree, setTree] = useState(true)
  const [limit, setLimit] = useState(50)
  const [skip, setSkip] = useState(0)
  const [page, setPage] = useState<MongoPage>()
  const [stats, setStats] = useState<MongoStats>()
  const [indexes, setIndexes] = useState<MongoIndex[]>()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const ticket = useRef(0)
  const browsing = mode === 'find' || mode === 'aggregate'
  const [applied, setApplied] = useState<MongoQuery>()

  async function run(view = mode, offset = 0, size = limit, previous?: MongoQuery) {
    const current = ++ticket.current
    setBusy(true)
    setError('')
    setPage(undefined)
    setApplied(undefined)
    setStats(undefined)
    setIndexes(undefined)
    setSkip(offset)
    try {
      if (view === 'stats') {
        const data = await mongoRequest(target, { action: 'stats', collection })
        if (current === ticket.current) setStats(data)
      } else if (view === 'indexes') {
        const data = await mongoRequest(target, { action: 'indexes', collection })
        if (current === ticket.current) setIndexes(data)
      } else {
        const query =
          previous ?? (view === 'find' ? findQuery(filter, sort, projection) : aggregateQuery(pipeline))
        const data = await mongoRequest(target, { ...query, collection, skip: offset, limit: size })
        if (current === ticket.current) {
          setPage(data)
          setApplied(query)
        }
      }
    } catch (e) {
      if (current === ticket.current) setError(String(e))
    } finally {
      if (current === ticket.current) setBusy(false)
    }
  }
  useEffect(() => {
    run()
    return () => {
      ticket.current++
    }
  }, [target.id, target.database, collection])

  return (
    <div className="table-panel mongo-panel">
      <div className="table-tools">
        {(Object.keys(views) as View[]).map((key) => (
          <button
            key={key}
            className={mode === key ? 'on' : ''}
            aria-pressed={mode === key}
            onClick={() => {
              if (key === mode) return
              setMode(key)
              run(key)
            }}
          >
            {views[key]}
          </button>
        ))}
        <span className="grow" />
        <span className="mongo-name" title={target.database + '.' + collection}>
          {target.database}.{collection}
        </span>
        <b className="mongo-readonly">只读</b>
        <button className="icon" title="刷新" disabled={busy} onClick={() => run(mode, skip, limit, applied)}>
          <RefreshCw />
        </button>
      </div>
      {browsing && (
        <form
          className="mongo-editor"
          onSubmit={(e) => {
            e.preventDefault()
            run()
          }}
          onKeyDown={(e) => {
            if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
              e.preventDefault()
              if (!busy) run()
            }
          }}
        >
          {mode === 'find' ? (
            <div className="mongo-inputs">
              <label>
                过滤器
                <textarea
                  rows={2}
                  spellCheck={false}
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                  placeholder='{"amount":{"$gt":100}}'
                />
              </label>
              <label>
                排序
                <textarea
                  rows={2}
                  spellCheck={false}
                  value={sort}
                  onChange={(e) => setSort(e.target.value)}
                  placeholder='{"_id":-1}'
                />
              </label>
              <label>
                字段投影
                <textarea
                  rows={2}
                  spellCheck={false}
                  value={projection}
                  onChange={(e) => setProjection(e.target.value)}
                  placeholder='{"_id":0,"amount":1}'
                />
              </label>
            </div>
          ) : (
            <label>
              聚合管道 · JSON 数组
              <textarea
                rows={4}
                spellCheck={false}
                value={pipeline}
                onChange={(e) => setPipeline(e.target.value)}
                placeholder='[{"$match":{"amount":{"$gt":100}}}]'
              />
            </label>
          )}
          <div className="mongo-actions">
            <button className="primary" title="Ctrl + Enter" disabled={busy}>
              <Play />
              {mode === 'find' ? '查询' : '执行聚合'}
            </button>
            <span className="note">
              {mode === 'find' ? '扩展 JSON · 排序 1 升序，-1 降序' : '禁用 $out、$merge 和服务器脚本'}
            </span>
            <span className="grow" />
            <button type="button" aria-pressed={tree} onClick={() => setTree(true)}>
              <Braces />
              JSON 树
            </button>
            <button type="button" aria-pressed={!tree} onClick={() => setTree(false)}>
              <Table2 />
              表格
            </button>
          </div>
        </form>
      )}
      {busy ? (
        <div className="empty">正在加载…</div>
      ) : error ? (
        <div className="error-panel" role="alert">
          {error}
        </div>
      ) : page ? (
        <div className="grid-scroll">
          {!page.documents.length ? (
            <div className="empty">没有匹配的文档</div>
          ) : tree ? (
            page.documents.map((row, i) => (
              <div className="mongo-doc" key={i}>
                <JsonNode
                  name={'#' + (skip + i + 1) + (row.truncated ? ' · 已截断' : '')}
                  value={row.value}
                  expanded={i === 0}
                />
              </div>
            ))
          ) : (
            <DocumentsTable page={page} skip={skip} />
          )}
        </div>
      ) : stats ? (
        <div className="structure">
          <h3>集合统计</h3>
          <dl className="mongo-stats">
            <dt>文档数</dt>
            <dd>{number(stats.count)}</dd>
            <dt>数据大小</dt>
            <dd>{bytesText(stats.size)}</dd>
            <dt>存储大小</dt>
            <dd>{bytesText(stats.storage)}</dd>
            <dt>索引数</dt>
            <dd>{number(stats.indexes)}</dd>
            <dt>索引大小</dt>
            <dd>{bytesText(stats.index_size)}</dd>
          </dl>
        </div>
      ) : (
        indexes && (
          <div className="grid-scroll">
            <table>
              <thead>
                <tr>
                  <th>索引名</th>
                  <th>键与方向</th>
                  <th>唯一</th>
                  <th>稀疏</th>
                  <th>TTL（秒）</th>
                </tr>
              </thead>
              <tbody>
                {indexes.map((index) => (
                  <tr key={index.name}>
                    <td>{index.name}</td>
                    <td>
                      <code>{JSON.stringify(index.keys)}</code>
                    </td>
                    <td>{index.unique ? '是' : '否'}</td>
                    <td>{index.sparse ? '是' : '否'}</td>
                    <td>{number(index.ttl_seconds)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
            {!indexes.length && <div className="empty">暂无索引</div>}
          </div>
        )
      )}
      {browsing && (
        <div className="pager">
          <label className="size">
            每页
            <select
              aria-label="每页文档数"
              value={limit}
              disabled={busy}
              onChange={(e) => {
                const next = Number(e.target.value)
                setLimit(next)
                run(mode, 0, next, applied)
              }}
            >
              {[10, 20, 50, 100].map((n) => (
                <option key={n}>{n}</option>
              ))}
            </select>
          </label>
          <button
            className="icon"
            title="上一页"
            disabled={!skip || busy}
            onClick={() => run(mode, skip - limit, limit, applied)}
          >
            <ChevronLeft />
          </button>
          <strong>第 {skip / limit + 1} 页</strong>
          <button
            className="icon"
            title="下一页"
            disabled={!page?.has_more || busy}
            onClick={() => run(mode, skip + limit, limit, applied)}
          >
            <ChevronRight />
          </button>
          <span>本页 {page?.documents.length ?? 0} 条</span>
          {page?.documents.some((row) => row.truncated) && <span className="mongo-cut">大文档已截断</span>}
          <span className="grow" />
          {demo && <span>演示数据</span>}
        </div>
      )}
    </div>
  )
}

function DocumentsTable({ page, skip }: { page: MongoPage; skip: number }) {
  const keys = [...new Set(page.documents.flatMap((doc) => Object.keys(doc.value)))]
  const columns = keys.slice(0, 80)
  return (
    <>
      {columns.length < keys.length && (
        <p className="note">表格仅显示前 80 个字段，其他字段可在 JSON 树查看。</p>
      )}
      <table className="mongo-table">
        <thead>
          <tr>
            <th>#</th>
            {columns.map((key) => (
              <th key={key}>{key}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {page.documents.map(({ value, truncated }, i) => (
            <tr key={i}>
              <td>
                {skip + i + 1}
                {truncated && ' · 已截断'}
              </td>
              {columns.map((key) => {
                const v = Object.hasOwn(value, key) ? value[key] : undefined
                const text = v === undefined ? '—' : typeof v === 'string' ? v : JSON.stringify(v)
                return (
                  <td key={key} title={text}>
                    {text}
                  </td>
                )
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </>
  )
}

function JsonNode({ name, value, expanded = false }: { name: string; value: unknown; expanded?: boolean }) {
  const [open, setOpen] = useState(expanded)
  const [visible, setVisible] = useState(50)
  if (value === null || typeof value !== 'object')
    return (
      <div className="mongo-scalar">
        <span>{name}</span>{' '}
        <code className={typeof value === 'string' ? 'string' : ''}>{JSON.stringify(value)}</code>
      </div>
    )
  const keys = Object.keys(value)
  const array = Array.isArray(value)
  return (
    <details open={open} onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>
        <span>{name}</span> <small>{array ? '[' + keys.length + ']' : '{ ' + keys.length + ' }'}</small>
        {!open && <em>{JSON.stringify(value).slice(0, 180)}</em>}
      </summary>
      {open && (
        <div className="mongo-children">
          {keys.slice(0, visible).map((key) => (
            <JsonNode
              key={key}
              name={array ? '[' + key + ']' : JSON.stringify(key)}
              value={(value as Record<string, unknown>)[key]}
            />
          ))}
          {keys.length > visible && <button onClick={() => setVisible(visible + 50)}>展开更多字段</button>}
        </div>
      )}
    </details>
  )
}
