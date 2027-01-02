import { MonitorPanel } from './MonitorPanel'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import {
  Activity,
  Braces,
  ChevronDown,
  Database,
  FileCode2,
  GitCompareArrows,
  Network,
  ListFilter,
  PanelLeftOpen,
  Plus,
  Server,
  Table2,
  X,
} from 'lucide-react'
import { demo, profiles as list, remove, save } from './api'
import {
  dbKey,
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
import { MongoPanel } from './MongoPanel'
import './style.css'
import { BuilderPanel } from './BuilderPanel'
import { ErPanel } from './ErPanel'
import { SyncPanel } from './SyncPanel'
import { TransferWizard } from './TransferWizard'

const tableTab = (target: Target, table: Relation): Tab => ({
  ...target,
  table,
  key: labelOf({ ...target, table }),
  title: titleOf(table),
  sql: '',
})
function mongoTab(scope: Scope): Tab {
  return {
    ...scope,
    key: labelOf(scope),
    title: scope.table?.name ?? (scope.database || 'MongoDB 库列表'),
    sql: '',
  }
}

function App() {
  const [profiles, setProfiles] = useState<Profile[]>([])
  const [loading, setLoading] = useState(true)
  const [redisRevision, setRedisRevision] = useState<Record<string, number>>({})
  const [error, setError] = useState('')
  const [editing, setEditing] = useState<Profile | null>()
  const [tabs, setTabs] = useState<Tab[]>([])
  const [active, activate] = useState('')
  const [transfer, setTransfer] = useState<Scope>()
  const [importRevision, setImportRevision] = useState(0)
  const [side, sidebar] = useState(true)
  const [opening, setOpening] = useState<Target>()
  const [focus, select] = useState<Scope>()
  const [history, record] = useState<LogEntry[]>([])
  const [menu, setMenu] = useState(false)
  const [cursors, move] = useState<Record<string, Cursor>>({})
  const queryId = useRef(0)
  const catalog = useCatalog(profiles)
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
    if (profiles.find((p) => p.id === scope.id)?.driver === 'mongodb') {
      show(mongoTab(scope))
      return
    }
    select(scope)
    if (!scope.table && profiles.find((p) => p.id === scope.id)?.driver === 'redis') {
      show({ ...scope, tool: 'redis', key: 'redis' + dbKey(scope), title: 'Redis 键浏览', sql: '' })
      return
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
    if (['mongodb', 'redis'].includes(profiles.find((p) => p.id === t.id)?.driver ?? '')) {
      pick(t)
      return
    }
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
        .filter(
          (tab) =>
            tab.id !== p.id ||
            (!tab.binding &&
              !tab.tool &&
              !tab.table &&
              editing.driver !== 'mongodb' &&
              p.driver !== 'mongodb' &&
              p.driver !== 'redis'),
        )
        .map((tab) => (tab.id === p.id ? { ...tab, ...t } : tab))
      setTabs(next)
      if (!next.some((tab) => tab.key === active)) activate(next[0]?.key ?? '')
    }
    if (p.driver === 'mongodb') show(mongoTab(t))
    if (p.driver === 'redis') {
      setRedisRevision((revisions) => ({ ...revisions, [p.id]: (revisions[p.id] ?? 0) + 1 }))
      show({ ...t, tool: 'redis', key: 'redis' + dbKey(t), title: 'Redis 键浏览', sql: '' })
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
  const transferTarget = focus ?? target
  const transferProfile = profiles.find((p) => p.id === transferTarget?.id)
  const relational =
    transferTarget && transferProfile && !['redis', 'mongodb'].includes(transferProfile.driver)
  const connected = target && catalog.dbs[target.id] && !catalog.errors[target.id]
  return (
    <div className="app">
      <Header
        add={() => setEditing(null)}
        query={() => newQuery()}
        monitor={
          transferTarget && transferProfile
            ? () =>
                show({
                  id: transferTarget.id,
                  database: transferTarget.database,
                  tool: 'monitor',
                  key: 'monitor' + dbKey(transferTarget),
                  title: '性能监控 · ' + transferProfile.name,
                  sql: '',
                })
            : undefined
        }
        transfer={relational ? () => setTransfer(transferTarget) : undefined}
        openTool={
          relational
            ? (tool) =>
                show({
                  id: transferTarget.id,
                  database: transferTarget.database,
                  table: transferTarget.table,
                  tool,
                  key: tool + dbKey(transferTarget),
                  title: { er: 'ER 图', builder: '查询构建器', sync: '数据同步' }[tool],
                  sql: '',
                })
            : undefined
        }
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
                    {t.tool === 'monitor' ? (
                      <Activity />
                    ) : profiles.find((p) => p.id === t.id)?.driver === 'mongodb' ? (
                      <Braces />
                    ) : t.tool === 'sync' ? (
                      <GitCompareArrows />
                    ) : t.tool === 'builder' ? (
                      <ListFilter />
                    ) : t.tool ? (
                      <Network />
                    ) : t.table ? (
                      <Table2 />
                    ) : (
                      <FileCode2 />
                    )}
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
              {t.tool === 'monitor' ? (
                <MonitorPanel
                  target={t}
                  active={active === t.key}
                  profile={profiles.find((p) => p.id === t.id)!}
                />
              ) : t.tool === 'redis' ? (
                <RedisPanel
                  key={redisRevision[t.id] ?? 0}
                  target={t}
                  profile={profiles.find((p) => p.id === t.id)!}
                />
              ) : profiles.find((p) => p.id === t.id)?.driver === 'mongodb' ? (
                <MongoPanel target={t} catalog={catalog} select={pick} />
              ) : t.tool === 'builder' ? (
                <BuilderPanel
                  target={t}
                  catalog={catalog}
                  toEditor={(binding) => {
                    const n = ++queryId.current
                    show({
                      id: t.id,
                      database: t.database,
                      sql: binding.preview.sql,
                      key: 'query' + n,
                      title: '查询 ' + n,
                      binding: binding.preview.params.length ? binding : undefined,
                    })
                  }}
                />
              ) : t.tool === 'sync' ? (
                <SyncPanel
                  key={JSON.stringify(profiles)}
                  scope={t}
                  profiles={profiles}
                  catalog={catalog}
                  refresh={(side) => {
                    void catalog.load(side, true)
                    setImportRevision((n) => n + 1)
                  }}
                />
              ) : t.tool === 'er' ? (
                <ErPanel target={t} catalog={catalog} />
              ) : t.table ? (
                <TablePanel
                  importRevision={importRevision}
                  active={active === t.key}
                  tab={{ ...t, table: t.table }}
                  catalog={catalog}
                />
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
            <RedisPanel key={dbKey(target)} target={target} profile={profile} />
          ) : (
            !current &&
            !loading && (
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
            )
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
        {current && !current.tool && !current.table && profile?.driver !== 'mongodb' && (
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
      {transfer && (
        <TransferWizard
          scope={transfer}
          connection={profiles.find((p) => p.id === transfer.id)?.name ?? ''}
          close={() => setTransfer(undefined)}
          refresh={() => {
            void catalog.load(transfer, true)
            setImportRevision((n) => n + 1)
          }}
        />
      )}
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
