import { RedisNodes } from './RedisNodes'
import { modeLabel, redisProfile, type RedisTopology } from './redis'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import {
  Activity,
  ArrowLeftRight,
  GitCompareArrows,
  Check,
  ChevronDown,
  CircleHelp,
  Clock3,
  Network,
  ListFilter,
  Eye,
  EyeOff,
  FilePlus2,
  FlaskConical,
  History,
  Palette,
  Plus,
  Trash2,
  X,
} from 'lucide-react'
import mysql from 'simple-icons/icons/mysql.svg'
import postgres from 'simple-icons/icons/postgresql.svg'
import sqlite from 'simple-icons/icons/sqlite.svg'
import redis from 'simple-icons/icons/redis.svg'
import mongodb from 'simple-icons/icons/mongodb.svg'
import { parseMongoUri, validMongoDatabase } from './mongo'
import { drivers, type Driver, type Profile } from './model'
import { filterHistory, type HistorySort, type HistoryStatus, type LogEntry } from './historyFilter'
import { demo, testConnection } from './api'

export type { LogEntry }
export const themes = { dark: '深海蓝', ink: '曜石黑', light: '晴空白', jade: '竹青绿' }
export type Theme = keyof typeof themes

export function DriverIcon({ driver, size = 19 }: { driver: Driver; size?: number }) {
  const url = 'url(' + { mysql, postgres, sqlite, redis, mongodb }[driver] + ')'
  return (
    <i
      aria-label={drivers[driver]}
      className={'driver ' + driver}
      style={{ width: size, height: size, maskImage: url, WebkitMaskImage: url }}
    />
  )
}

export function Modal({
  title,
  children,
  close,
  wide = false,
}: {
  title: string
  children: ReactNode
  close: () => void
  wide?: boolean
}) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const dialog = ref.current!
    dialog.showModal()
    return () => dialog.close()
  }, [])
  return (
    <dialog
      ref={ref}
      aria-label={title}
      className={wide ? 'wide' : ''}
      onCancel={(e) => {
        e.preventDefault()
        close()
      }}
    >
      <div className="modal-head">
        <h2>{title}</h2>
        <button className="icon" aria-label="关闭对话框" onClick={close}>
          <X />
        </button>
      </div>
      {children}
    </dialog>
  )
}

const defaults = (driver: Driver) => ({
  driver,
  host: driver === 'sqlite' ? '' : '127.0.0.1',
  port:
    driver === 'mysql'
      ? 3306
      : driver === 'postgres'
        ? 5432
        : driver === 'redis'
          ? 6379
          : driver === 'mongodb'
            ? 27017
            : 0,
  database: driver === 'postgres' ? 'postgres' : '',
  user: driver === 'mysql' ? 'root' : driver === 'postgres' ? 'postgres' : '',
  tls: driver === 'mysql' || driver === 'postgres',
  redis: undefined,
  authSource: driver === 'mongodb' ? 'admin' : undefined,
  db_index: 0,
  timeout_ms: driver === 'redis' || driver === 'mongodb' ? 8000 : 0,
})

export function ProfileModal({
  current,
  save,
  remove,
  close,
}: {
  current?: Profile
  save: (profile: Profile, password?: string) => Promise<void>
  remove: (id: string) => Promise<void>
  close: () => void
}) {
  const [form, set] = useState<Profile>(
    () =>
      current ?? {
        id: crypto.randomUUID?.() ?? crypto.getRandomValues(new Uint32Array(4)).join('-'),
        name: '',
        ...defaults('mysql'),
      },
  )
  const [password, setPassword] = useState<string>()
  const [show, reveal] = useState(false)
  const [deleting, confirmDelete] = useState(false)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [testing, setTesting] = useState(false)
  const [topology, setTopology] = useState<RedisTopology | null>(null)
  const [testResult, setTestResult] = useState('')
  const file = form.driver === 'sqlite'
  const redisConnection = form.driver === 'redis'
  const mongo = form.driver === 'mongodb'
  const optionalUser = redisConnection || mongo
  const uri = useRef<HTMLInputElement>(null)
  const change = (patch: Partial<Profile>) => {
    setTestResult('')
    setError('')
    set((prev) => ({ ...prev, ...patch }))
  }
  function checkedProfile(): Profile {
    let profile = {
      ...form,
      name: form.name.trim(),
      host: form.host.trim(),
      database: form.database.trim(),
    }
    if (redisConnection) profile = redisProfile(profile)
    if (!profile.name) throw Error('请输入连接名称')
    if (file && !profile.database) throw Error('请输入 SQLite 文件路径')
    if (!file && (!profile.host || (!optionalUser && !form.user.trim())))
      throw Error('请填写主机和所需的用户名')
    if (!file && /[@/]/.test(profile.host)) throw Error('主机仅填写地址，请将账号和密码填入对应字段')
    if (!file && (!Number.isInteger(profile.port) || profile.port < 1 || profile.port > 65535))
      throw Error('端口须为 1 到 65535 的整数')
    if (mongo) {
      if (uri.current?.value) throw Error('请先解析或清空 URI')
      if (password && !form.user.trim()) throw Error('使用密码时请填写用户名')
      if (form.user.includes('://') || (form.user.includes(':') && form.user.includes('@')))
        throw Error('用户名中不能包含连接串')
      profile.authSource = form.authSource?.trim() || 'admin'
      if (
        !validMongoDatabase(profile.authSource) ||
        (profile.database && !validMongoDatabase(profile.database))
      ) {
        throw Error('默认库或认证库名称无效')
      }
      if (
        profile.timeout_ms &&
        (!Number.isInteger(profile.timeout_ms) || profile.timeout_ms < 100 || profile.timeout_ms > 120000)
      ) {
        throw Error('超时须为 100 到 120000 毫秒')
      }
    }
    return profile
  }
  return (
    <Modal wide={!deleting} title={deleting ? '删除连接' : current ? '编辑连接' : '新建连接'} close={close}>
      <form
        inert={testing}
        onChange={() => setTestResult('')}
        onSubmit={async (e) => {
          e.preventDefault()
          setBusy(true)
          try {
            if (deleting) await remove(form.id)
            else {
              await save(checkedProfile(), file ? '' : password)
            }
            close()
          } catch (e) {
            setError(String(e))
          } finally {
            setBusy(false)
          }
        }}
      >
        {deleting ? (
          <p>确定删除连接「{form.name}」并关闭相关标签？数据库中的数据不会被删除。</p>
        ) : (
          <>
            <div className="driver-options">
              {(Object.keys(drivers) as Driver[]).map((d) => (
                <button
                  key={d}
                  type="button"
                  className={form.driver === d ? 'on' : ''}
                  onClick={() => {
                    if (d !== form.driver) {
                      change(defaults(d))
                      setPassword('')
                    }
                  }}
                >
                  <DriverIcon driver={d} />
                  {drivers[d]}
                </button>
              ))}
            </div>
            <label>
              连接名称
              <input
                autoFocus
                required
                value={form.name}
                placeholder="例如：电商主库"
                onChange={(e) => change({ name: e.target.value })}
              />
            </label>
            {file ? (
              <label>
                SQLite 文件路径
                <input
                  required
                  placeholder="输入完整路径，文件不存在时创建"
                  value={form.database}
                  onChange={(e) => change({ database: e.target.value })}
                />
              </label>
            ) : (
              <>
                {mongo && (
                  <details className="mongo-uri">
                    <summary>从 MongoDB URI 填入（可选）</summary>
                    <div className="pair">
                      <input
                        aria-label="MongoDB URI"
                        type="password"
                        ref={uri}
                        autoComplete="off"
                        placeholder="单主机 mongodb:// 地址，仅用于解析"
                      />
                      <button
                        type="button"
                        className="secondary"
                        onClick={() => {
                          try {
                            const parsed = parseMongoUri(uri.current!.value)
                            change(parsed.fields)
                            setPassword(parsed.password)
                            reveal(false)
                            uri.current!.value = ''
                          } catch (e) {
                            setError(String(e))
                          }
                        }}
                      >
                        解析 URI
                      </button>
                    </div>
                  </details>
                )}
                {redisConnection && (
                  <label>
                    Redis 模式
                    <select
                      aria-label="Redis 模式"
                      className="redis-mode"
                      value={form.redis?.mode ?? 'standalone'}
                      onChange={(e) => {
                        const mode = e.target.value
                        change({
                          redis:
                            mode === 'cluster'
                              ? { mode, nodes: [''] }
                              : mode === 'sentinel'
                                ? { mode, nodes: [''], master: '' }
                                : undefined,
                          db_index: mode === 'cluster' ? 0 : form.db_index,
                          host: '127.0.0.1',
                          port: 6379,
                        })
                      }}
                    >
                      {Object.entries(modeLabel).map(([mode, label]) => (
                        <option key={mode} value={mode}>
                          {label}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                {redisConnection && form.redis ? (
                  <>
                    <label>
                      {form.redis.mode === 'cluster' ? '集群节点' : '哨兵节点'}（每行一个 主机:端口）
                      <textarea
                        required
                        value={form.redis.nodes.join('\n')}
                        placeholder={
                          form.redis.mode === 'cluster'
                            ? 'cache-1:7000\ncache-2:7001'
                            : 'sentinel-1:26379\nsentinel-2:26379'
                        }
                        onChange={(e) =>
                          change({ redis: { ...form.redis!, nodes: e.target.value.split('\n') } })
                        }
                      />
                    </label>
                    {form.redis.mode === 'sentinel' && (
                      <label>
                        主节点名
                        <input
                          required
                          value={form.redis.master}
                          placeholder="mymaster"
                          onChange={(e) =>
                            change({
                              redis: { mode: 'sentinel', nodes: form.redis!.nodes, master: e.target.value },
                            })
                          }
                        />
                      </label>
                    )}
                  </>
                ) : (
                  <div className="pair">
                    <label>
                      主机
                      <input required value={form.host} onChange={(e) => change({ host: e.target.value })} />
                    </label>
                    <label>
                      端口
                      <input
                        required
                        type="number"
                        min={1}
                        max={65535}
                        value={form.port || ''}
                        onChange={(e) => change({ port: Number(e.target.value) })}
                      />
                    </label>
                  </div>
                )}
                <label>
                  {optionalUser ? '用户名（可选）' : '用户名'}
                  <input
                    autoComplete="off"
                    required={!optionalUser}
                    value={form.user}
                    onChange={(e) => change({ user: e.target.value })}
                  />
                </label>
                <label>
                  密码
                  <div className="password">
                    <input
                      type={show ? 'text' : 'password'}
                      autoComplete="new-password"
                      value={password ?? ''}
                      onChange={(e) => setPassword(e.target.value)}
                      placeholder={current ? '不修改则保留当前会话密码' : '仅本次会话有效'}
                    />
                    <button
                      type="button"
                      className="icon"
                      aria-label="切换密码可见性"
                      onClick={() => reveal(!show)}
                    >
                      {show ? <EyeOff /> : <Eye />}
                    </button>
                  </div>
                </label>
                <label>
                  {redisConnection ? 'Redis 数据库索引' : '默认数据库'}
                  <input
                    type={redisConnection ? 'number' : 'text'}
                    min={redisConnection ? 0 : undefined}
                    disabled={form.redis?.mode === 'cluster'}
                    value={redisConnection ? (form.db_index ?? 0) : form.database}
                    placeholder={redisConnection ? '0' : '可选'}
                    onChange={(e) =>
                      change(
                        redisConnection
                          ? { db_index: Math.max(0, Number(e.target.value)) }
                          : { database: e.target.value },
                      )
                    }
                  />
                </label>
                {mongo && (
                  <label>
                    认证库（authSource）
                    <input
                      value={form.authSource ?? ''}
                      placeholder="admin"
                      onChange={(e) => change({ authSource: e.target.value })}
                    />
                  </label>
                )}
                {optionalUser && (
                  <label>
                    连接超时（毫秒）
                    <input
                      type="number"
                      min={100}
                      max={120000}
                      value={form.timeout_ms || 8000}
                      onChange={(e) => change({ timeout_ms: Number(e.target.value) })}
                    />
                  </label>
                )}
                <label className="check">
                  <input
                    type="checkbox"
                    checked={form.tls}
                    onChange={(e) => change({ tls: e.target.checked })}
                  />
                  使用 TLS 并验证服务器证书
                </label>
              </>
            )}
            <p className="note">
              {demo
                ? '演示模式仅使用内存示例库，忽略密码，不访问外部数据库。'
                : '密码仅在本次运行中保留。更改主机、端口、节点、模式、主节点名、账号、认证库或 TLS 后请重新输入。'}
            </p>
          </>
        )}
        {error && <p className="error">{error}</p>}
        {testResult && (
          <p
            className={
              testResult.startsWith('连接成功') || testResult.startsWith('演示参数') ? 'success' : 'error'
            }
          >
            {testResult}
          </p>
        )}
        {testResult && topology && !deleting && <RedisNodes data={topology} />}
        <div className="actions">
          {current && !deleting && (
            <button type="button" className="danger" onClick={() => confirmDelete(true)}>
              <Trash2 />
              删除连接
            </button>
          )}
          <span className="grow" />
          <button type="button" className="secondary" onClick={close}>
            取消
          </button>
          {!deleting && (
            <button
              type="button"
              className="secondary"
              disabled={busy || testing}
              onClick={async () => {
                setTesting(true)
                setTestResult('')
                setError('')
                try {
                  setTopology(await testConnection(checkedProfile(), file ? '' : password))
                  setTestResult(demo ? '演示参数校验通过，未连接服务器' : '连接成功')
                } catch (e) {
                  setTopology(null)
                  setTestResult(String(e))
                } finally {
                  setTesting(false)
                }
              }}
            >
              {testing ? '测试中…' : '测试连接'}
            </button>
          )}
          <button className={deleting ? 'destructive' : 'primary'} disabled={busy || testing}>
            {deleting ? '确认删除' : '保存连接'}
          </button>
        </div>
      </form>
    </Modal>
  )
}

type HistoryProps = {
  history: LogEntry[]
  restore: (entry: LogEntry) => void
  profiles: Profile[]
  clear: () => void
}

const historySorts: Record<HistorySort, string> = {
  recent: '最近执行',
  timeAsc: '时间升序',
  timeDesc: '时间降序',
  durationAsc: '耗时升序',
  durationDesc: '耗时降序',
}

function HistoryModal({ history, profiles, restore, clear, close }: HistoryProps & { close: () => void }) {
  const [keyword, setKeyword] = useState('')
  const [status, setStatus] = useState<HistoryStatus>('all')
  const [sort, setSort] = useState<HistorySort>('recent')
  const { rows, counts } = filterHistory(history, profiles, { keyword, status, sort })
  const statuses: Record<HistoryStatus, string> = {
    all: `全部 (${counts.all})`,
    success: `成功 (${counts.success})`,
    failure: `失败 (${counts.failure})`,
  }

  function resetFilters() {
    setKeyword('')
    setStatus('all')
  }

  return (
    <Modal close={close} title="查询历史" wide>
      <div className="pair modal-head">
        <input
          autoFocus
          type="search"
          className="grow"
          aria-label="搜索 SQL 或连接名"
          placeholder="搜索 SQL 或连接名"
          value={keyword}
          onChange={(e) => setKeyword(e.target.value)}
        />
        <div className="picker">
          <span aria-hidden="true">{statuses[status]}</span>
          <ChevronDown />
          <select
            aria-label="执行状态"
            value={status}
            onChange={(e) => setStatus(e.target.value as HistoryStatus)}
          >
            {Object.entries(statuses).map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </select>
        </div>
        <div className="picker">
          <span aria-hidden="true">{historySorts[sort]}</span>
          <ChevronDown />
          <select
            aria-label="历史排序"
            title="最近执行按记录顺序排列，时间排序仅比较时分秒"
            value={sort}
            onChange={(e) => setSort(e.target.value as HistorySort)}
          >
            {Object.entries(historySorts).map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </select>
        </div>
        <button className="secondary" onClick={resetFilters} disabled={!keyword && status === 'all'}>
          清除筛选
        </button>
      </div>
      <div className="history">
        {!counts.all ? (
          <p className="empty">当前会话还没有执行过查询。</p>
        ) : !rows.length ? (
          <p className="empty">没有匹配的查询，请调整或清除筛选条件。</p>
        ) : (
          rows.map(({ entry, index, name = '未知连接', ms }) => (
            <button
              key={index}
              onClick={() => {
                restore(entry)
                close()
              }}
            >
              <small>
                <Clock3 />
                {entry.time} ·
                <span className="col-name" title={name + ' / ' + entry.database}>
                  {name} / {entry.database}
                </span>
                ·<span className={entry.ok ? 'ok' : 'error'}>{entry.ok ? '成功' : '失败'}</span>·{' '}
                {ms === null ? '耗时未知' : ms + ' ms'}
              </small>
              <code>{entry.sql}</code>
            </button>
          ))
        )}
      </div>
      <div className="actions">
        <span role="status">
          匹配 {rows.length} / {counts.all} 条
        </span>
        <span className="note">仅保留本次会话最近 50 条，点击在新标签打开。</span>
        <span className="grow" />
        <button
          className="danger"
          disabled={!counts.all}
          onClick={() => {
            resetFilters()
            clear()
          }}
        >
          <Trash2 />
          清空全部历史
        </button>
      </div>
    </Modal>
  )
}

export function Header({
  add,
  query,
  transfer,
  openTool,
  monitor,
  ...historyProps
}: HistoryProps & {
  add: () => void
  query: () => void
  transfer?: () => void
  monitor?: () => void
  openTool?: (tool: 'er' | 'builder' | 'sync') => void
}) {
  const [theme, setTheme] = useState<Theme>(() => {
    const key = localStorage.getItem('qigo.theme') as Theme
    return Object.hasOwn(themes, key) ? key : 'dark'
  })
  const [popup, setPopup] = useState<'help' | 'history' | 'theme'>()
  const close = () => setPopup(undefined)
  useEffect(() => {
    document.documentElement.dataset.theme = theme
    localStorage.setItem('qigo.theme', theme)
  }, [theme])
  return (
    <header>
      <div className="brand">
        <img src="/mark.svg" alt="" />
        栖构数据库
      </div>
      <span className="divider" />
      <button className="primary" onClick={add}>
        <Plus />
        新建连接
      </button>
      <button onClick={query} title="新建查询 (Ctrl+N)">
        <FilePlus2 />
        新建查询
      </button>
      <button onClick={() => openTool?.('er')} disabled={!openTool} title="查看当前库的表关系">
        <Network />
        ER 图
      </button>
      <button onClick={() => openTool?.('builder')} disabled={!openTool} title="可视化构建 SELECT">
        <ListFilter />
        查询构建器
      </button>
      <button onClick={transfer} disabled={!transfer} title="选择关系数据库后导入或导出文件">
        <ArrowLeftRight />
        导入导出
      </button>
      <button onClick={() => openTool?.('sync')} disabled={!openTool} title="结构对比与数据同步">
        <GitCompareArrows />
        数据同步
      </button>
      <button onClick={monitor} disabled={!monitor} title="查看当前连接的性能与慢查询">
        <Activity />
        性能监控
      </button>
      <button onClick={() => setPopup('history')}>
        <History />
        查询历史
      </button>
      <span className="grow" />
      {demo && (
        <span className="demo" title="仅使用浏览器内存中的演示数据">
          <FlaskConical />
          演示模式
        </span>
      )}
      <span className="divider" />
      <div className="theme">
        <button onClick={() => setPopup(popup === 'theme' ? undefined : 'theme')}>
          <Palette />
          {themes[theme]}
          <ChevronDown size={13} />
        </button>
        {popup === 'theme' && (
          <>
            <div className="dismiss" onClick={close} />
            <div className="menu">
              {Object.entries(themes).map(([key, name]) => (
                <button
                  key={key}
                  onClick={() => {
                    setTheme(key as Theme)
                    close()
                  }}
                >
                  <i className={'swatch ' + key} />
                  {name}
                  {theme === key && <Check />}
                </button>
              ))}
            </div>
          </>
        )}
      </div>
      <button className="icon" title="使用帮助" onClick={() => setPopup('help')}>
        <CircleHelp />
      </button>
      {popup === 'history' && <HistoryModal {...historyProps} close={close} />}
      {popup === 'help' && (
        <Modal close={close} title="使用帮助">
          <div className="guide">
            <p>展开连接和数据库，点击表名浏览数据。使用连接右侧的「···」编辑或删除连接。</p>
            <p>双击表数据中的普通单元格，确认后按完整主键更新。查询结果、视图和无主键表只读。</p>
            <p>
              <kbd>Ctrl / ⌘ + Enter</kbd> 执行选区或整段
              SQL。每次请求独立连接，建议一次执行一条语句，结果最多显示 1,000 行。
            </p>
            <p>打开 MongoDB 集合后可用 JSON 过滤、排序和投影。聚合管道使用 JSON 数组，所有操作只读。</p>
            <p>选择关系数据库或表后，点「导入导出」预览文件、映射列或转储多张表。</p>
            <p>拖动编辑器下边缘调整高度。点击结果列头可在已加载数据中排序。</p>
            {demo && (
              <p>演示中的 SQL 使用 SQLite 语法。Redis 和 MongoDB 使用独立的示例数据，刷新页面即可重置。</p>
            )}
          </div>
        </Modal>
      )}
    </header>
  )
}
