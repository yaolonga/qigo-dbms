import { useEffect, useRef, useState } from 'react'
import {
  ChevronsDownUp,
  ChevronRight,
  Database,
  Ellipsis,
  Eye,
  Folder,
  FolderOpen,
  LoaderCircle,
  PanelLeftClose,
  Plus,
  RefreshCw,
  Search,
  Table2,
  X,
} from 'lucide-react'
import { request } from './api'
import {
  dbKey,
  drivers,
  initialDb,
  labelOf,
  titleOf,
  type Profile,
  type Target,
  type Scope,
  type Relation,
} from './model'
import { DriverIcon } from './ui'

export function useCatalog() {
  const [dbs, setDbs] = useState<Record<string, string[]>>({})
  const [tables, setTables] = useState<Record<string, Relation[]>>({})
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [busy, setBusy] = useState<Record<string, boolean>>({})
  const tickets = useRef(new Map<string, symbol>())
  async function load(target: Target, child = false) {
    const key = child ? dbKey(target) : target.id
    const ticket = Symbol()
    tickets.current.set(key, ticket)
    setBusy((b) => ({ ...b, [key]: true }))
    setErrors((e) => ({ ...e, [key]: '' }))
    try {
      if (child) {
        const rows = await request(target, { kind: 'tables' })
        if (tickets.current.get(key) === ticket) setTables((t) => ({ ...t, [key]: rows }))
      } else {
        const names = await request(target, { kind: 'databases' })
        if (tickets.current.get(key) === ticket) setDbs((d) => ({ ...d, [key]: names }))
      }
    } catch (e) {
      if (tickets.current.get(key) === ticket) setErrors((prev) => ({ ...prev, [key]: String(e) }))
    } finally {
      if (tickets.current.get(key) === ticket) setBusy((b) => ({ ...b, [key]: false }))
    }
  }
  function invalidate(id: string) {
    const keys = new Set([id, ...(dbs[id] ?? []).map((database) => dbKey({ id, database }))])
    for (const key of keys) tickets.current.delete(key)
    function omit<T>(previous: Record<string, T>) {
      return Object.fromEntries(Object.entries(previous).filter(([key]) => !keys.has(key)))
    }
    setDbs(omit)
    setTables(omit)
    setBusy(omit)
    setErrors(omit)
  }
  return { dbs, tables, errors, busy, load, invalidate }
}

export type Catalog = ReturnType<typeof useCatalog>
type Props = {
  profiles: Profile[]
  catalog: Catalog
  focus: Scope | undefined
  select: (scope: Scope) => void
  edit: (p?: Profile) => void
  collapse: () => void
  opening?: Target
}
export function Sidebar({ profiles, catalog, focus, select, edit, collapse, opening }: Props) {
  const [filter, search] = useState('')
  const [open, setOpen] = useState<Set<string>>(new Set())
  const { dbs, tables, errors, busy, load } = catalog
  const needle = filter.trim().toLowerCase()
  const matches = (s: string) => s.toLowerCase().includes(needle)
  function toggle(key: string) {
    const next = new Set(open)
    if (!next.delete(key)) next.add(key)
    setOpen(next)
  }
  function refresh() {
    for (const p of profiles) {
      if (!open.has(p.id)) continue
      load({ id: p.id, database: '' })
      for (const database of dbs[p.id] ?? []) {
        const t = { id: p.id, database }
        if (open.has(dbKey(t))) load(t, true)
      }
    }
  }
  useEffect(() => {
    if (!opening) return
    const { id, database } = opening
    setOpen((prev) => new Set([...prev, id, ...(database ? [dbKey(opening)] : [])]))
    load({ id, database: '' })
    if (database) load(opening, true)
  }, [opening])

  const hint = (key: string) =>
    busy[key] ? (
      <div className="tree-hint">
        <LoaderCircle className="spin" /> 正在加载
      </div>
    ) : errors[key] ? (
      <div className="tree-hint error">{errors[key]}</div>
    ) : null
  function databaseNode(p: Profile, database: string, matchParent: boolean) {
    const t = { id: p.id, database }
    const key = dbKey(t)
    const all = errors[key] ? [] : (tables[key] ?? [])
    const filtered = matchParent || matches(database) ? all : all.filter((r) => matches(titleOf(r)))
    if (!matchParent && !matches(database) && !filtered.length) return null
    const expanded = open.has(key) || !!(needle && filtered.length)
    return (
      <div key={database}>
        <button
          className={
            'tree-row db ' +
            (focus?.id === p.id && focus.database === database && !focus.table ? 'current' : '')
          }
          aria-expanded={expanded}
          onClick={() => {
            select(t)
            toggle(key)
            if (!expanded || errors[key]) load(t, true)
          }}
        >
          <ChevronRight className="arrow" />
          <Database className="db-icon" />
          <span>{database}</span>
        </button>
        {expanded && (
          <>
            {hint(key)}
            {!busy[key] && !errors[key] && tables[key]?.length === 0 && (
              <div className="tree-hint">暂无表或视图</div>
            )}
            {[false, true].map((view) => {
              const rows = filtered.filter((r) => r.view === view)
              if (!rows.length) return null
              const folder = key + (view ? 'views' : 'tables')
              const opened = !!needle || (view ? open.has(folder) : !open.has(folder))
              const Icon = opened ? FolderOpen : Folder
              return (
                <div key={folder}>
                  <button className="tree-row folder" aria-expanded={opened} onClick={() => toggle(folder)}>
                    <ChevronRight className="arrow" />
                    <Icon className="folder-icon" />
                    {view ? '视图' : '表'}
                    <small>{rows.length}</small>
                  </button>
                  {opened &&
                    rows.map((table) => {
                      const s = { ...t, table }
                      const name = titleOf(table)
                      return (
                        <button
                          className={
                            'tree-row leaf ' + (focus && labelOf(focus) === labelOf(s) ? 'current' : '')
                          }
                          key={labelOf(s)}
                          title={name}
                          onClick={() => select(s)}
                        >
                          {view ? <Eye /> : <Table2 />}
                          <span>{name}</span>
                        </button>
                      )
                    })}
                </div>
              )
            })}
          </>
        )}
      </div>
    )
  }
  const nodes = profiles
    .map((p) => {
      const byName = matches(p.name) || matches(drivers[p.driver])
      const children = (errors[p.id] ? [] : (dbs[p.id] ?? []))
        .map((db) => databaseNode(p, db, byName))
        .filter(Boolean)
      if (!byName && !children.length) return null
      const expanded = open.has(p.id) || !!(needle && children.length)
      return (
        <div className="connection" key={p.id}>
          <div className="connection-head">
            <button
              className="tree-row root"
              title={drivers[p.driver] + ' · ' + (p.driver === 'sqlite' ? p.database : p.host + ':' + p.port)}
              aria-expanded={expanded}
              onClick={() => {
                toggle(p.id)
                select({ id: p.id, database: initialDb(p) })
                if (!expanded || errors[p.id]) load({ id: p.id, database: '' })
              }}
            >
              <ChevronRight className="arrow" />
              <DriverIcon driver={p.driver} size={21} />
              <span>{p.name}</span>
              <i className={'dot ' + (errors[p.id] ? 'bad' : dbs[p.id] ? 'ok' : '')} />
            </button>
            <button className="icon" aria-label={'管理 ' + p.name} onClick={() => edit(p)}>
              <Ellipsis />
            </button>
          </div>
          {expanded && (
            <>
              {hint(p.id)}
              {children}
            </>
          )}
        </div>
      )
    })
    .filter(Boolean)
  return (
    <aside>
      <div className="nav-head">
        <h2>连接导航</h2>
        <span className="grow" />
        <button
          className="icon"
          title="全部折叠"
          onClick={() => {
            search('')
            setOpen(new Set())
          }}
        >
          <ChevronsDownUp />
        </button>
        <button className="icon" title="刷新连接树" onClick={refresh}>
          <RefreshCw className={Object.values(busy).some(Boolean) ? 'spin' : ''} />
        </button>
        <button className="icon" title="收起侧栏" onClick={collapse}>
          <PanelLeftClose />
        </button>
      </div>
      <div className="search">
        <Search />
        <input value={filter} onChange={(e) => search(e.target.value)} placeholder="搜索连接、数据库或表" />
        {filter && (
          <button className="icon" onClick={() => search('')}>
            <X />
          </button>
        )}
      </div>
      <div className="tree">
        {nodes.length ? (
          nodes
        ) : (
          <div className="empty">
            {filter ? (
              '未找到匹配项'
            ) : (
              <button onClick={() => edit()}>
                <Plus />
                添加连接
              </button>
            )}
          </div>
        )}
      </div>
    </aside>
  )
}
