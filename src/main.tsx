import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { ChevronDown, Database, FileCode2, PanelLeftOpen, Plus, Server, Table2, X } from 'lucide-react'
import { demo, profiles as list, remove, save } from './api'
import {
  drivers,
  initialDb,
  labelOf,
  sampleSql,
  titleOf,
  type Profile,
  type Relation,
  type Scope,
  type Tab,
  type Target,
} from './model'
import { Sidebar, useCatalog } from './Sidebar'
import { Header, ProfileModal, type LogEntry } from './ui'
import { QueryPanel, RedisPanel, TablePanel, type Cursor } from './Workspace'
import './style.css'

const tableTab = (target: Target, table: Relation): Tab => ({
  ...target,
  table,
  key: labelOf({ ...target, table }),
  title: titleOf(table),
  sql: '',
})
function App() {
  const [profiles, setProfiles] = useState<Profile[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState('')
  const [editing, setEditing] = useState<Profile | null>()
  const [tabs, setTabs] = useState<Tab[]>([])
  const [active, activate] = useState('')
  const [side, sidebar] = useState(true)
  const [opening, setOpening] = useState<Target>()
  const [focus, select] = useState<Scope>()
  const [history, record] = useState<LogEntry[]>([])
  const [menu, setMenu] = useState(false)
  const [cursors, move] = useState<Record<string, Cursor>>({})
  const queryId = useRef(0)
  const catalog = useCatalog()
  const current = tabs.find((t) => t.key === active)
  const target = current ?? focus
  const profile = profiles.find((p) => p.id === target?.id)
  const pos = cursors[active] ?? { line: 1, col: 1 }

  useEffect(() => {
    list()
      .then((rows) => {
        setProfiles(rows)
        const p = rows[0]
        if (!p) return
        const target = { id: p.id, database: initialDb(p) }
        select(target)
        if (demo && p.id === 'shop') {
          const [orders, customers] = ['orders', 'customers'].map((name) =>
            tableTab(target, { name, schema: '', view: false }),
          )
          setOpening(target)
          select(orders)
          setTabs([{ ...target, title: '查询 1', sql: sampleSql, key: 'example' }, orders, customers])
          activate('example')
          queryId.current = 1
        }
      })
      .catch((e) => setError(String(e)))
      .finally(() => setLoading(false))
  }, [])

  useLayoutEffect(() => {
    document.querySelector('.tab.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [active])
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (document.querySelector('dialog[open]')) return
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'n') {
        e.preventDefault()
        newQuery()
      }
      if (e.key === 'Escape') setMenu(false)
    }
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  })

  function show(t: Tab) {
    setTabs((prev) => (prev.some((row) => row.key === t.key) ? prev : [...prev, t]))
    activate(t.key)
    setMenu(false)
    select(t)
  }
  function pick(scope: Scope) {
    select(scope)
    if (!scope.table && profiles.find((p) => p.id === scope.id)?.driver === 'redis') {
      setTabs([])
      activate('')
    }
    if (scope.table) show(tableTab(scope, scope.table))
  }
  function newQuery(entry?: LogEntry) {
    const p = profiles[0]
    if (!p) {
      setEditing(null)
      return
    }
    const t = entry ?? focus ?? target ?? { id: p.id, database: initialDb(p) }
    const n = ++queryId.current
    if (!catalog.dbs[t.id]) catalog.load({ id: t.id, database: '' })
    show({ id: t.id, database: t.database, sql: entry?.sql ?? '', key: 'query' + n, title: '查询 ' + n })
  }
  function close(key: string) {
    const rest = tabs.filter((t) => t.key !== key)
    setTabs(rest)
    if (active === key) {
      const next = rest[Math.max(0, tabs.findIndex((t) => t.key === key) - 1)]
      activate(next?.key ?? '')
      if (next) select(next)
    }
  }
  async function saveConnection(p: Profile, password?: string) {
    await save(p, password)
    setProfiles(await list())
    const t = { id: p.id, database: initialDb(p) }
    setOpening(t)
    select(t)
    sidebar(true)
    if (editing) {
      catalog.invalidate(p.id)
      const next = tabs
        .filter((tab) => tab.id !== p.id || !tab.table)
        .map((tab) => (tab.id === p.id ? { ...tab, ...t } : tab))
      setTabs(next)
      if (!next.some((tab) => tab.key === active)) activate(next[0]?.key ?? '')
    }
  }
  async function deleteConnection(id: string) {
    await remove(id)
    catalog.invalidate(id)
    const rows = await list()
    setProfiles(rows)
    const rest = tabs.filter((t) => t.id !== id)
    setTabs(rest)
    record((h) => h.filter((t) => t.id !== id))
    if (current?.id === id) activate(rest[0]?.key ?? '')
    if (focus?.id === id) select(rows[0] ? { id: rows[0].id, database: initialDb(rows[0]) } : undefined)
  }
  const connected = target && catalog.dbs[target.id] && !catalog.errors[target.id]
  return (
    <div className="app">
      <Header
        add={() => setEditing(null)}
        query={() => newQuery()}
        history={history}
        restore={newQuery}
        profiles={profiles}
        clear={() => record([])}
      />
      <div className="workspace">
        <div hidden={!side} className="side-wrap">
          <Sidebar
            profiles={profiles}
            catalog={catalog}
            focus={focus}
            select={pick}
            edit={(p) => setEditing(p ?? null)}
            collapse={() => sidebar(false)}
            opening={opening}
          />
        </div>
        <main>
          <div className="tab-strip">
            {!side && (
              <button className="icon" title="展开侧栏" onClick={() => sidebar(true)}>
                <PanelLeftOpen />
              </button>
            )}
            <div className="tabs">
              {tabs.map((t) => (
                <div key={t.key} className={'tab ' + (active === t.key ? 'active' : '')}>
                  <button className="tab-label" onClick={() => show(t)} title={t.database + ' / ' + t.title}>
                    {t.table ? <Table2 /> : <FileCode2 />}
                    <span>{t.title}</span>
                  </button>
                  <button className="close icon" title={'关闭 ' + t.title} onClick={() => close(t.key)}>
                    <X />
                  </button>
                </div>
              ))}
              <button className="icon plus" title="新增查询标签" onClick={() => newQuery()}>
                <Plus />
              </button>
            </div>
            {!!tabs.length && (
              <div className="tab-menu">
                <button className="icon" title="所有标签" onClick={() => setMenu(true)}>
                  <ChevronDown />
                </button>
                {menu && (
                  <>
                    <div className="dismiss" onClick={() => setMenu(false)} />
                    <div className="menu">
                      {tabs.map((t) => (
                        <button key={t.key} onClick={() => show(t)}>
                          {t.title} · {t.database}
                        </button>
                      ))}
                    </div>
                  </>
                )}
              </div>
            )}
          </div>
          {tabs.map((t) => (
            <div className="pane" key={t.key} hidden={active !== t.key}>
              {t.table ? (
                <TablePanel active={active === t.key} tab={{ ...t, table: t.table }} catalog={catalog} />
              ) : (
                <QueryPanel
                  tab={t}
                  profiles={profiles}
                  catalog={catalog}
                  patch={(patch) => {
                    setTabs((prev) => prev.map((tab) => (tab.key === t.key ? { ...tab, ...patch } : tab)))
                    if (patch.id) select({ ...t, ...patch })
                  }}
                  log={(entry) => record((h) => [entry, ...h].slice(0, 50))}
                  cursor={(pos) => move((all) => ({ ...all, [t.key]: pos }))}
                  autoRun={t.key === 'example'}
                />
              )}
            </div>
          ))}
          {!current && !loading && profile?.driver === 'redis' && target ? (
            <RedisPanel target={{ id: target.id, database: target.database }} />
          ) : !current && !loading && (
            <div className="welcome">
              <img src="/mark.svg" alt="" />
              <h1>栖构数据库</h1>
              {error ? (
                <p className="error">{error}</p>
              ) : (
                <p>
                  {profiles.length
                    ? '从左侧选择数据库和表，或打开一个查询标签'
                    : '新建连接，开始管理你的数据库'}
                </p>
              )}
              <button className="primary" onClick={() => newQuery()}>
                <Plus />
                {profiles.length ? '新建查询' : '新建连接'}
              </button>
            </div>
          )}
        </main>
      </div>
      <footer>
        <i className={'dot ' + (connected ? 'ok' : '')} />
        {connected ? '已连接' : '未连接'}
        {profile && (
          <>
            <span className="divider" />
            <Server />
            {profile.name}
            {target?.database && (
              <>
                <span className="divider" />
                <Database />
                {target.database}
              </>
            )}
          </>
        )}
        <span className="grow" />
        {current && !current.table && (
          <>
            行 {pos.line}，列 {pos.col}
            <span className="divider" />
          </>
        )}
        {profile && (
          <>
            {drivers[profile.driver]}
            <span className="divider" />
          </>
        )}
        UTF-8
      </footer>
      {editing !== undefined && (
        <ProfileModal
          current={editing ?? undefined}
          save={saveConnection}
          remove={deleteConnection}
          close={() => setEditing(undefined)}
        />
      )}
    </div>
  )
}
createRoot(document.getElementById('root')!).render(<App />)
