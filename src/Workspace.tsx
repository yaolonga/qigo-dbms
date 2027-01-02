import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { basicSetup } from 'codemirror'
import { EditorView, keymap, placeholder } from '@codemirror/view'
import { EditorState, Prec } from '@codemirror/state'
import { sql, MySQL, PostgreSQL, SQLite } from '@codemirror/lang-sql'
import { syntaxHighlighting, HighlightStyle } from '@codemirror/language'
import { tags } from '@lezer/highlight'
import {
  AlertCircle,
  Braces,
  ChevronDown,
  Database,
  Eraser,
  LoaderCircle,
  PanelsTopLeft,
  Play,
  RefreshCw,
  Table2,
  WandSparkles,
} from 'lucide-react'
import {
  initialDb,
  titleOf,
  type Grid,
  type Profile,
  type Relation,
  type Structure,
  type Tab,
  type Target,
  type RedisKey,
  type RedisValue,
} from './model'
import { DriverIcon, type LogEntry } from './ui'
import { DataGrid, StructureView } from './Grid'
import { request } from './api'
import type { Catalog } from './Sidebar'

const syntax = HighlightStyle.define([
  { tag: tags.keyword, color: 'var(--keyword)', fontWeight: '600' },
  { tag: tags.comment, color: 'var(--comment)' },
  { tag: [tags.string, tags.special(tags.string)], color: 'var(--orange)' },
  { tag: [tags.number, tags.bool], color: 'var(--literal)' },
  { tag: tags.operator, color: 'var(--operator)' },
  { tag: tags.punctuation, color: 'var(--sub)' },
  { tag: tags.name, color: 'var(--code)' },
])
const dialects = { mysql: MySQL, postgres: PostgreSQL, sqlite: SQLite, redis: SQLite }
function ErrorBox({ error }: { error: string }) {
  return (
    <div className="error-panel" role="alert">
      <AlertCircle />
      <div>
        <b>执行失败</b>
        <pre>{error}</pre>
      </div>
    </div>
  )
}
function Loading() {
  return (
    <div className="empty">
      <LoaderCircle className="spin" />
      正在执行…
    </div>
  )
}

export type Cursor = { line: number; col: number }
type QueryProps = {
  tab: Tab
  profiles: Profile[]
  catalog: Catalog
  patch: (patch: Partial<Tab>) => void
  log: (entry: LogEntry) => void
  cursor: (pos: Cursor) => void
  autoRun: boolean
}
export function QueryPanel({ tab, profiles, catalog, patch, log, cursor, autoRun }: QueryProps) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView>(null)
  const parent = useRef<HTMLDivElement>(null)
  const execute = useRef<() => void>(() => {})
  const generation = useRef(0)
  const [grid, setGrid] = useState<Grid>()
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [ms, setMs] = useState(0)
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(50)
  const [full, setFull] = useState(false)
  const [height, setHeight] = useState<number>()
  const profile = profiles.find((p) => p.id === tab.id)!
  const databases = catalog.dbs[tab.id] ?? []
  const driver = profile.driver
  async function run() {
    const state = view.current?.state
    const selected = state?.sliceDoc(state.selection.main.from, state.selection.main.to).trim()
    const sql = selected || state?.doc.toString().trim()
    if (!sql || busy) return
    setBusy(true)
    setError('')
    setPage(1)
    setGrid(undefined)
    const start = performance.now()
    const ticket = ++generation.current
    let ok = false
    try {
      const data = await request(tab, { kind: 'query', sql })
      if (ticket === generation.current) setGrid(data)
      ok = true
    } catch (e) {
      if (ticket === generation.current) setError(String(e))
    } finally {
      if (ticket === generation.current) {
        const ms = Number((performance.now() - start).toFixed(1))
        setMs(ms)
        setBusy(false)
        log({ id: tab.id, database: tab.database, time: new Date().toLocaleTimeString('zh-CN'), sql, ok, ms })
      }
    }
  }
  execute.current = run
  useLayoutEffect(() => {
    const editor = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc: tab.sql,
        extensions: [
          Prec.highest(
            keymap.of([
              {
                key: 'Mod-Enter',
                run: () => {
                  execute.current()
                  return true
                },
              },
            ]),
          ),
          basicSetup,
          placeholder('输入 SQL 语句，按 Ctrl + Enter 执行'),
          sql({ dialect: dialects[driver] }),
          syntaxHighlighting(syntax),
          EditorView.contentAttributes.of({ 'aria-label': 'SQL 编辑器' }),
          EditorView.updateListener.of((update) => {
            if (update.docChanged) patch({ sql: update.state.doc.toString() })
            if (update.selectionSet || update.docChanged) {
              const pos = update.state.selection.main.head
              const line = update.state.doc.lineAt(pos)
              cursor({ line: line.number, col: pos - line.from + 1 })
            }
          }),
        ],
      }),
    })
    view.current = editor
    return () => {
      view.current = null
      editor.destroy()
    }
  }, [driver])
  // A profile may be edited while a query is still running.
  useLayoutEffect(() => {
    setGrid(undefined)
    setError('')
    setBusy(false)
    setFull(false)
    return () => {
      generation.current++
    }
  }, [
    tab.id,
    tab.database,
    profile.host,
    profile.port,
    profile.driver,
    profile.database,
    profile.user,
    profile.tls,
  ])
  useEffect(() => {
    if (autoRun) execute.current()
  }, [])
  function replace(value: string) {
    const editor = view.current!
    editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: value } })
    editor.focus()
  }
  async function formatSql() {
    const editor = view.current!
    const { doc, selection } = editor.state
    try {
      const { sqlFormatEdit } = await import('./sqlFormat')
      // Don't apply a late import to a different document or selection.
      if (view.current !== editor || editor.state.doc !== doc || !editor.state.selection.eq(selection)) return
      const edit = sqlFormatEdit(editor.state, driver)
      if (edit) editor.dispatch(edit)
      editor.focus()
    } catch {
      if (view.current === editor) {
        setError('格式化失败，请重试')
        editor.focus()
      }
    }
  }
  function target(t: Target) {
    patch(t)
    if (!catalog.dbs[t.id]) catalog.load({ id: t.id, database: '' })
  }
  return (
    <div className="query-panel" ref={parent}>
      <div className="query-tools" hidden={full}>
        <button
          className="primary run"
          onClick={run}
          title="运行选中内容或全部 SQL (Ctrl+Enter)"
          disabled={busy || !tab.sql.trim()}
        >
          <Play fill="currentColor" />
          运行
        </button>
        <span className="divider" />
        <button onClick={formatSql} title="格式化选中内容或全部 SQL" disabled={!tab.sql.trim()}>
          <WandSparkles />
          格式化
        </button>
        <button onClick={() => replace('')} disabled={!tab.sql}>
          <Eraser />
          清空
        </button>
        <span className="grow" />
        <div className="picker">
          <DriverIcon driver={driver} size={18} />
          <span>{profile.name}</span>
          <ChevronDown />
          <select
            aria-label="查询连接"
            disabled={busy}
            value={tab.id}
            onChange={(e) => {
              const p = profiles.find((p) => p.id === e.target.value)!
              target({ id: p.id, database: initialDb(p) })
            }}
          >
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </div>
        <div className="picker">
          <Database />
          <span>{tab.database || '默认数据库'}</span>
          <ChevronDown />
          <select
            aria-label="查询数据库"
            disabled={busy}
            value={tab.database}
            onChange={(e) => target({ id: tab.id, database: e.target.value })}
          >
            {[...new Set([tab.database, ...databases])].map((name) => (
              <option key={name} value={name}>
                {name || '默认数据库'}
              </option>
            ))}
          </select>
        </div>
      </div>
      <div className="editor" hidden={full} ref={host} style={{ height }} />
      <div
        className="resizer"
        hidden={full}
        role="separator"
        title="拖动调整编辑器高度"
        onPointerDown={(e) => e.currentTarget.setPointerCapture(e.pointerId)}
        onPointerMove={(e) => {
          if (e.currentTarget.hasPointerCapture(e.pointerId)) {
            setHeight(
              Math.max(
                90,
                Math.min(
                  parent.current!.clientHeight - 220,
                  e.clientY - host.current!.getBoundingClientRect().top,
                ),
              ),
            )
          }
        }}
        onDoubleClick={() => setHeight(undefined)}
      />
      {busy ? (
        <Loading />
      ) : error ? (
        <ErrorBox error={error} />
      ) : grid ? (
        <DataGrid
          grid={grid}
          ms={ms}
          page={page}
          size={size}
          paginate={(p, s) => {
            setPage(p)
            setSize(s)
          }}
          full={full}
          maximize={() => setFull(!full)}
        />
      ) : (
        <div className="empty">
          <PanelsTopLeft />
          运行 SQL 后在此查看结果
        </div>
      )}
    </div>
  )
}

export function TablePanel({
  tab,
  catalog,
  active,
}: {
  tab: Tab & { table: Relation }
  catalog: Catalog
  active: boolean
}) {
  const [structure, setStructure] = useState(false)
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(50)
  const [grid, setGrid] = useState<Grid>()
  const [meta, setMeta] = useState<Structure>()
  const [error, setError] = useState('')
  const [ms, setMs] = useState(0)
  const [revision, setRevision] = useState(0)
  const reload = () => setRevision((r) => r + 1)
  useEffect(() => {
    if (!active) return
    let current = true
    setError('')
    setGrid(undefined)
    setMeta(undefined)
    const start = performance.now()
    async function load() {
      try {
        if (structure) {
          const data = await request(tab, { kind: 'describe', table: tab.table })
          if (current) setMeta(data)
        } else {
          const data = await request(tab, { kind: 'browse', table: tab.table, page, size })
          if (current) {
            const pages = Math.max(1, Math.ceil((data.total ?? 0) / size))
            if (page > pages) {
              setPage(pages)
              return
            }
            setMs(Number((performance.now() - start).toFixed(1)))
            setGrid(data)
          }
        }
      } catch (e) {
        if (current) setError(String(e))
      }
    }
    load()
    return () => {
      current = false
    }
  }, [structure, page, size, revision, active])
  if (!active) return null
  return (
    <div className="table-panel">
      <div className="table-tools">
        <button className={!structure ? 'on' : ''} onClick={() => setStructure(false)}>
          <Table2 />
          表数据
        </button>
        <button className={structure ? 'on' : ''} onClick={() => setStructure(true)}>
          <Braces />
          表结构
        </button>
        <span className="grow" />
        <span>
          {tab.database} / {titleOf(tab.table)}
        </span>
        {(structure || error) && (
          <button
            title="重新加载"
            className="icon"
            onClick={() => {
              reload()
              catalog.load(tab, true)
            }}
          >
            <RefreshCw />
          </button>
        )}
      </div>
      {error ? (
        <ErrorBox error={error} />
      ) : structure && meta ? (
        <StructureView data={meta} />
      ) : !structure && grid ? (
        <DataGrid
          table={tab}
          reload={reload}
          grid={grid}
          page={page}
          size={size}
          ms={ms}
          paginate={(p, s) => {
            setPage(p)
            setSize(s)
          }}
        />
      ) : (
        <Loading />
      )}
    </div>
  )
}

export function RedisPanel({ target }: { target: Target }) {
  const [pattern, setPattern] = useState('*')
  const [keys, setKeys] = useState<RedisKey[]>([])
  const [cursor, setCursor] = useState(0)
  const [value, setValue] = useState<RedisValue>()
  const [ttl, setTtl] = useState('')
  const [command, setCommand] = useState('PING')
  const [reply, setReply] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [loadingMore, setLoadingMore] = useState(false)

  async function scan(reset = true) {
    if (reset) {
      setBusy(true)
      setKeys([])
      setCursor(0)
      setValue(undefined)
    } else setLoadingMore(true)
    setError('')
    try {
      const data = await request(target, { kind: 'redisScan', cursor: reset ? 0 : cursor, pattern, count: 50 })
      setKeys((previous) => (reset ? data.keys : [...previous, ...data.keys]))
      setCursor(data.cursor)
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
      setLoadingMore(false)
    }
  }

  async function showKey(key: string, nextCursor = 0) {
    setError('')
    try {
      const data = await request(target, { kind: 'redisGetKey', key, cursor: nextCursor, limit: 50 })
      setValue(data)
      setTtl(data.ttl_ms < 0 ? '-1' : String(Math.ceil(data.ttl_ms / 1000)))
    } catch (e) {
      setError(String(e))
    }
  }

  async function removeKey() {
    if (!value || !window.confirm(`确认删除 Redis 键「${value.key}」？此操作不可撤销。`)) return
    try {
      await request(target, { kind: 'redisDeleteKey', key: value.key })
      setValue(undefined)
      await scan(true)
    } catch (e) {
      setError(String(e))
    }
  }

  async function updateTtl() {
    if (!value) return
    const seconds = Number(ttl)
    if (!Number.isInteger(seconds) || seconds < -1) {
      setError('TTL 必须是 -1 或不小于 0 的整数')
      return
    }
    if (!window.confirm(`确认将「${value.key}」的 TTL 修改为 ${seconds === -1 ? '永久' : seconds + ' 秒'}？`)) return
    try {
      await request(target, { kind: 'redisExpireKey', key: value.key, ttl_seconds: seconds })
      await showKey(value.key, 0)
      await scan(true)
    } catch (e) {
      setError(String(e))
    }
  }

  async function runCommand() {
    if (!command.trim()) return
    setBusy(true)
    setError('')
    try {
      const data = await request(target, { kind: 'redisCommand', command })
      setReply(data.output + (data.truncated ? '\n…结果已截断' : ''))
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
    }
  }

  useEffect(() => {
    scan(true)
    // The selected Redis connection is the data source for this panel.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [target.id, target.database])

  return (
    <div className="table-panel redis-panel">
      <div className="table-tools">
        <b>Redis 键浏览</b>
        <span className="note">DB {target.database || '0'} · SCAN 分页</span>
        <span className="grow" />
        <form
          className="redis-search"
          onSubmit={(e) => {
            e.preventDefault()
            scan(true)
          }}
        >
          <input aria-label="键搜索模式" value={pattern} onChange={(e) => setPattern(e.target.value)} placeholder="键 pattern，例如 user:*" />
          <button className="primary">搜索</button>
        </form>
      </div>
      {error && <ErrorBox error={error} />}
      <div className="redis-layout">
        <section className="redis-keys" aria-label="Redis 键列表">
          {busy && !keys.length ? <Loading /> : !keys.length ? <div className="empty">没有匹配的键</div> : keys.map((row) => (
            <button key={row.key} className={'redis-key ' + (value?.key === row.key ? 'selected' : '')} onClick={() => showKey(row.key)}>
              <span className="grow"><b>{row.key}</b><small>{row.kind}</small></span>
              <span className="ttl">{row.ttl_ms === -1 ? '永久' : row.ttl_ms === -2 ? '不存在' : Math.ceil(row.ttl_ms / 1000) + ' 秒'}</span>
            </button>
          ))}
          {!!cursor && <button className="secondary more" disabled={loadingMore} onClick={() => scan(false)}>{loadingMore ? '加载中…' : '加载下一页'}</button>}
        </section>
        <section className="redis-detail" aria-label="Redis 键详情">
          {value ? (
            <>
              <div className="redis-detail-head"><div><h3>{value.key}</h3><span className="note">{value.kind} · {value.ttl_ms === -1 ? '永久' : value.ttl_ms + ' ms'}</span></div><button className="danger" onClick={removeKey}>删除键</button></div>
              <label className="pair redis-ttl"><span>TTL（秒，-1 永久）</span><input type="number" min={-1} value={ttl} onChange={(e) => setTtl(e.target.value)} /><button onClick={updateTtl}>修改 TTL</button></label>
              <pre className="redis-value">{value.value || '(空值)'}</pre>
              {value.truncated && <button className="secondary" onClick={() => showKey(value.key, value.cursor)}>继续加载值</button>}
            </>
          ) : <div className="empty">选择一个键查看值、类型和 TTL</div>}
          <div className="redis-command">
            <h3>Redis 命令</h3>
            <div className="pair"><input value={command} onChange={(e) => setCommand(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') runCommand() }} placeholder="只读命令优先，例如 PING、GET key" /><button className="primary" disabled={busy} onClick={runCommand}>执行</button></div>
            {reply && <pre className="redis-value command-output">{reply}</pre>}
            <p className="note">FLUSHALL、FLUSHDB、SHUTDOWN、CONFIG、KEYS 等危险命令会被拦截。</p>
          </div>
        </section>
      </div>
    </div>
  )
}
