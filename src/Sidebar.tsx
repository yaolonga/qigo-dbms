import { useDeferredValue, useEffect, useMemo, useRef, useState } from 'react'
import {
  ArrowDownAZ,
  ArrowUpZA,
  ChevronsDownUp,
  ChevronRight,
  CircleAlert,
  CircleHelp,
  Database,
  Ellipsis,
  Eye,
  Folder,
  FolderOpen,
  Braces,
  History,
  KeyRound,
  LoaderCircle,
  PanelLeftClose,
  Plus,
  RefreshCw,
  Search,
  Table2,
  X,
} from 'lucide-react'
import { mongoRequest, request } from './api'
import {
  connectionKinds,
  indexConnections,
  kindLabels,
  searchConnections,
  type KindFilter,
  type NameSort,
} from './connectionSearch'
import {
  intersectSummary,
  recentConnections,
  summarizeConnections,
  type ConnectionSummary,
  type SummaryFilter,
} from './connectionSummary'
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

export function useCatalog(profiles: Profile[]) {
  const [dbs, setDbs] = useState<Record<string, string[]>>({})
  const [tables, setTables] = useState<Record<string, Relation[]>>({})
  const [errors, setErrors] = useState<Record<string, string>>({})
  const [busy, setBusy] = useState<Record<string, boolean>>({})
  const tickets = useRef(new Map<string, { id: string; pending: boolean }>())
  async function load(target: Target, child = false) {
    const key = child ? dbKey(target) : target.id
    const mongo = profiles.find((p) => p.id === target.id)?.driver === 'mongodb'
    // The tree and collection overview may mount together after saving a profile.
    if (mongo && tickets.current.get(key)?.pending) return
    const ticket = { id: target.id, pending: true }
    tickets.current.set(key, ticket)
    setBusy((b) => ({ ...b, [key]: true }))
    setErrors((e) => ({ ...e, [key]: '' }))
    try {
      if (child) {
        const rows = mongo
          ? (await mongoRequest(target, { action: 'collections' })).map((stats) => ({
              name: stats.name,
              schema: '',
              view: false,
              stats,
            }))
          : await request(target, { kind: 'tables' })
        if (tickets.current.get(key) === ticket) setTables((t) => ({ ...t, [key]: rows }))
      } else {
        const names = await request(target, { kind: 'databases' })
        if (tickets.current.get(key) === ticket) setDbs((d) => ({ ...d, [key]: names }))
      }
    } catch (e) {
      if (tickets.current.get(key) === ticket) setErrors((prev) => ({ ...prev, [key]: String(e) }))
    } finally {
      ticket.pending = false
      if (tickets.current.get(key) === ticket) setBusy((b) => ({ ...b, [key]: false }))
    }
  }
  function invalidate(id: string) {
    // Include the default database even if listing databases failed or is still pending.
    const keys = new Set([id])
    for (const [key, ticket] of tickets.current) if (ticket.id === id) keys.add(key)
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
const lists = {
  recent: { label: '最近使用', icon: History, hint: '按本窗口的选择顺序，最近的在前' },
  incomplete: { label: '信息不全', icon: CircleAlert, hint: '检查连接名称、种类和必填项' },
  missingPassword: { label: '未填密码', icon: KeyRound, hint: '仅包括明确未填密码的网络连接' },
  unknownPassword: { label: '密码待确认', icon: CircleHelp, hint: '无法从连接列表判断是否未填密码' },
}

type SummaryProps = {
  totals: ConnectionSummary
  matches: ReturnType<typeof intersectSummary>
  list?: SummaryFilter
  setList: (list?: SummaryFilter) => void
}

function SummaryDetails({ totals, matches, list, setList }: SummaryProps) {
  const kindTotals = connectionKinds
    .filter((key) => totals.byKind[key])
    .map((key) => kindLabels[key] + ' ' + totals.byKind[key])
  if (totals.byKind.unknown) kindTotals.push('未知种类 ' + totals.byKind.unknown)
  return (
    <div
      className="note"
      style={{
        maxHeight: '32vh',
        overflow: 'auto',
        overflowWrap: 'anywhere',
        background: 'var(--base)',
        borderRadius: 6,
      }}
    >
      <p style={{ padding: '6px 10px' }}>
        {kindTotals.length ? '全部连接 · ' + kindTotals.join(' · ') : '暂无连接'}
      </p>
      <div className="connection-head" style={{ padding: '0 10px' }}>
        <span className="grow">筛选清单</span>匹配 / 全部
      </div>
      {(Object.keys(lists) as SummaryFilter[]).map((key) => {
        const { label, icon: Icon, hint } = lists[key]
        const total = totals[key].size
        const active = list === key
        if (!active && !total && key === 'unknownPassword') return null
        const unavailable = key === 'missingPassword' && !total && totals.unknownPassword.size > 0
        return (
          <button
            key={key}
            className="tree-row"
            aria-pressed={active}
            disabled={!active && !total}
            title={hint}
            style={{ background: active ? 'var(--selected)' : undefined }}
            onClick={() => setList(active ? undefined : key)}
          >
            <Icon />
            <span className="grow">{label}</span>
            <span className="note">{unavailable ? '未知' : matches[key].length + ' / ' + total}</span>
          </button>
        )
      })}
      {totals.unknownPassword.size > 0 && (
        <p style={{ padding: '4px 10px 8px' }}>连接列表未提供密码状态，可点「···」重新填写。</p>
      )}
    </div>
  )
}

type Props = {
  profiles: Profile[]
  passwordStatus?: ReadonlyMap<string, boolean>
  catalog: Catalog
  focus: Scope | undefined
  select: (scope: Scope) => void
  edit: (p?: Profile) => void
  collapse: () => void
  opening?: Target
}
export function Sidebar({
  profiles,
  passwordStatus,
  catalog,
  focus,
  select,
  edit,
  collapse,
  opening,
}: Props) {
  const [filter, setFilter] = useState('')
  const [kind, setKind] = useState<KindFilter>('all')
  const [sort, setSort] = useState<NameSort>('asc')
  const [showSummary, setShowSummary] = useState(false)
  const [list, setList] = useState<SummaryFilter>()
  const [recent, setRecent] = useState(new Set<string>())
  const previousSelection = useRef({ focus, empty: !profiles.length })
  const [open, setOpen] = useState<Set<string>>(new Set())
  const [closedMatches, setClosedMatches] = useState<Set<string>>(new Set())
  const { dbs, tables, errors, busy, load } = catalog
  const keyword = useDeferredValue(filter)
  const index = useMemo(() => indexConnections(profiles, sort), [profiles, sort])
  const { rows, counts } = useMemo(
    () => searchConnections(index, { keyword, kind }, { dbs, tables, errors }),
    [index, keyword, kind, dbs, tables, errors],
  )
  const summary = useMemo(() => summarizeConnections(profiles, passwordStatus), [profiles, passwordStatus])
  useEffect(() => {
    // 启动和删除后自动选中的首项不算使用。点击同一连接时 focus 也会更新。
    const previous = previousSelection.current
    previousSelection.current = { focus, empty: !summary.total }
    const automatic = previous.focus ? !summary.ids.has(previous.focus.id) : previous.empty
    const selected = !automatic && previous.focus !== focus ? focus?.id : undefined
    setRecent((ids) => recentConnections(summary.ids, ids, selected))
    if (!summary.total) setList(undefined)
  }, [summary, focus])
  const totals = useMemo(() => ({ ...summary, recent }), [summary, recent])
  const needsMatches = showSummary || !!list
  const matches = useMemo(
    () => (needsMatches ? intersectSummary(rows, totals) : undefined),
    [needsMatches, rows, totals],
  )
  const visible = list && matches ? matches[list] : rows

  function search(value: string) {
    setFilter(value)
    if (closedMatches.size) setClosedMatches(new Set())
  }
  function clearFilters() {
    search('')
    setKind('all')
    setList(undefined)
  }
  // 只临时展开命中的路径。收起搜索结果不会改变清除搜索后的树。
  function expandedFor(key: string, revealed: boolean, defaultOpen = false) {
    return revealed ? !closedMatches.has(key) : open.has(key) !== defaultOpen
  }
  function toggle(key: string, revealed: boolean) {
    const update = revealed ? setClosedMatches : setOpen
    update((previous) => {
      const next = new Set(previous)
      if (!next.delete(key)) next.add(key)
      return next
    })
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
    clearFilters()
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
  function databaseNode(p: Profile, database: string, relations?: Relation[]) {
    const t = { id: p.id, database }
    const key = dbKey(t)
    const filtered = errors[key] ? [] : (relations ?? tables[key] ?? [])
    const revealed = !!relations
    const expanded = expandedFor(key, revealed)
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
            toggle(key, revealed)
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
              <div className="tree-hint">{p.driver === 'mongodb' ? '暂无集合' : '暂无表或视图'}</div>
            )}
            {[false, true].map((view) => {
              const rows = filtered.filter((r) => r.view === view)
              if (!rows.length) return null
              const folder = key + (view ? 'views' : 'tables')
              const opened = expandedFor(folder, revealed, !view)
              const Icon = opened ? FolderOpen : Folder
              return (
                <div key={folder}>
                  <button
                    className="tree-row folder"
                    aria-expanded={opened}
                    onClick={() => toggle(folder, revealed)}
                  >
                    <ChevronRight className="arrow" />
                    <Icon className="folder-icon" />
                    {p.driver === 'mongodb' ? '集合' : view ? '视图' : '表'}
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
                          {p.driver === 'mongodb' ? <Braces /> : view ? <Eye /> : <Table2 />}
                          <span>{name}</span>
                          {table.stats?.count != null && <small>{table.stats.count.toLocaleString()}</small>}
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
  function connectionNode({ profile: p, databases }: (typeof rows)[number]) {
    const expanded = expandedFor(p.id, !!databases)
    const issues = summary.incomplete.get(p.id)
    const name = p.name?.trim() || '未命名连接'
    return (
      <div className="connection" key={p.id}>
        <div className="connection-head">
          <button
            className="tree-row root"
            title={
              issues
                ? '请检查' + issues.join('、')
                : kindLabels[p.driver] + ' · ' + (p.driver === 'sqlite' ? p.database : p.host + ':' + p.port)
            }
            aria-expanded={expanded}
            onClick={() => {
              toggle(p.id, !!databases)
              select({ id: p.id, database: initialDb(p) })
              if (!expanded || errors[p.id]) load({ id: p.id, database: '' })
            }}
          >
            <ChevronRight className="arrow" />
            {Object.hasOwn(drivers, p.driver) ? <DriverIcon driver={p.driver} size={21} /> : <Database />}
            <span>{name}</span>
            <i className={'dot ' + (errors[p.id] ? 'bad' : dbs[p.id] ? 'ok' : '')} />
          </button>
          <button className="icon" aria-label={'管理 ' + name} onClick={() => edit(p)}>
            <Ellipsis />
          </button>
        </div>
        {issues && list === 'incomplete' && (
          <div className="tree-hint" style={{ overflowWrap: 'anywhere' }}>
            请检查{issues.join('、')}
          </div>
        )}
        {expanded && (
          <>
            {hint(p.id)}
            {databases
              ? databases.map(({ database, relations }) => databaseNode(p, database, relations))
              : !errors[p.id] && dbs[p.id]?.map((database) => databaseNode(p, database))}
          </>
        )}
      </div>
    )
  }
  // 输入框先回显，延迟的关键词更新前复用上一次的树。
  const nodes = useMemo(
    () => visible.map(connectionNode),
    [visible, summary, list, open, closedMatches, catalog, focus, select, edit],
  )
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
            setShowSummary(false)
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
        <input
          aria-label="搜索连接、主机、种类、数据库、表或集合"
          title="用空格分隔多个关键词，同时匹配连接名称、主机、种类或已加载的库表"
          value={filter}
          onChange={(e) => search(e.target.value)}
          placeholder="搜索连接、库表或集合"
        />
        {filter && (
          <button className="icon" aria-label="清除搜索" onClick={() => search('')}>
            <X />
          </button>
        )}
      </div>
      <div className="search">
        <select
          className="grow note"
          aria-label="数据库种类"
          title={`${kind === 'all' ? '全部种类' : kindLabels[kind]} · ${counts[kind]} 个匹配连接`}
          style={{ color: 'var(--text)', textOverflow: 'ellipsis' }}
          value={kind}
          onChange={(e) => setKind(e.target.value as KindFilter)}
        >
          <option value="all">全部种类 ({counts.all})</option>
          {connectionKinds.map((key) => (
            <option key={key} value={key}>
              {kindLabels[key]} ({counts[key]})
            </option>
          ))}
        </select>
        <button
          className="icon"
          disabled={list === 'recent'}
          title={
            list === 'recent'
              ? lists.recent.hint
              : sort === 'asc'
                ? '名称升序，点击按名称降序'
                : '名称降序，点击按名称升序'
          }
          onClick={() => setSort(sort === 'asc' ? 'desc' : 'asc')}
        >
          {list === 'recent' ? <History /> : sort === 'asc' ? <ArrowDownAZ /> : <ArrowUpZA />}
        </button>
      </div>
      <div style={{ margin: '0 9px 4px', minWidth: 0 }}>
        <div className="connection-head">
          <button
            className="tree-row grow"
            aria-expanded={showSummary}
            style={{ padding: '0 6px', gap: 6 }}
            title={`${list ? lists[list].label : '连接汇总'} · 显示 ${visible.length} 个，共 ${summary.total} 个`}
            onClick={() => setShowSummary(!showSummary)}
          >
            <ChevronRight className="arrow" />
            <span className="grow">{list ? lists[list].label : '连接汇总'}</span>
            <span className="note">
              {visible.length} / {summary.total}
            </span>
          </button>
          {list && (
            <button className="icon" aria-label="清除清单筛选" onClick={() => setList(undefined)}>
              <X />
            </button>
          )}
        </div>
        {showSummary && matches && (
          <SummaryDetails totals={totals} matches={matches} list={list} setList={setList} />
        )}
      </div>
      <div className="tree" aria-busy={keyword !== filter}>
        {nodes.length ? (
          nodes
        ) : (
          <div className="empty">
            {filter || kind !== 'all' || list ? (
              <div>
                <p role="status">未找到匹配项</p>
                <button onClick={clearFilters}>清除筛选</button>
              </div>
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
