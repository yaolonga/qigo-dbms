import { useCallback, useEffect, useRef, useState } from 'react'
import { Activity, ArrowDown, ArrowUp, ArrowUpDown, Pause, Play, RefreshCw, Search } from 'lucide-react'
import { request, demo } from './api'
import { drivers, type Profile, type Target } from './model'
import {
  monitorRows,
  perSecond,
  type MonitorReport,
  type Section,
  type Sort,
  type StopTarget,
} from './monitor'
import { Modal } from './ui'
import './monitor.css'

const sections = { sessions: '活跃会话', locks: '锁等待', slow: '慢查询' }
const actions = { cancel: '取消查询', terminate: '终止会话' }
type Sample = { report: MonitorReport; time: number; rates: [string, string][] }

export function MonitorPanel({
  target,
  profile,
  active,
}: {
  target: Target
  profile: Profile
  active: boolean
}) {
  const { id, database } = target
  const driver = profile.driver
  const sql = driver === 'mysql' || driver === 'postgres'
  const [sample, setSample] = useState<Sample>()
  const [interval, setIntervalSeconds] = useState(5)
  const [paused, setPaused] = useState(false)
  const [visible, setVisible] = useState(!document.hidden)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')
  const [section, setSection] = useState<Section>(driver === 'redis' ? 'slow' : 'sessions')
  const [filter, setFilter] = useState('')
  const [sort, setSort] = useState<Sort>()
  const [pending, setPending] = useState<StopTarget>()
  const [stopping, setStopping] = useState(false)
  const [detail, setDetail] = useState<string>()
  const running = useRef(false)
  const load = useCallback(async () => {
    if (running.current) return
    running.current = true
    setBusy(true)
    try {
      const report = await request({ id, database }, { kind: 'monitor' })
      const time = Date.now()
      setSample((last) => {
        const rates: [string, string][] = []
        const elapsed = time - (last?.time ?? time)
        if (report.queries != null)
          rates.push(['QPS', perSecond(report.queries, last?.report.queries, elapsed)])
        if (report.transactions != null)
          rates.push(['TPS', perSecond(report.transactions, last?.report.transactions, elapsed)])
        return { report, time, rates }
      })
      setError('')
    } catch (e) {
      setError(String(e))
    } finally {
      running.current = false
      setBusy(false)
    }
  }, [id, database])
  useEffect(() => {
    function changed() {
      setVisible(!document.hidden)
    }
    document.addEventListener('visibilitychange', changed)
    return () => document.removeEventListener('visibilitychange', changed)
  }, [])
  const auto = active && visible && !paused && !pending && !detail && !stopping
  useEffect(() => {
    if (!auto) return
    void load()
    const timer = window.setInterval(load, interval * 1000)
    return () => window.clearInterval(timer)
  }, [auto, load, interval])

  async function stop() {
    if (!pending?.confirmed || stopping) return
    setStopping(true)
    setNotice('')
    try {
      await request({ id, database }, { kind: 'stopSession', target: pending })
      setNotice(
        (demo ? '模拟执行完成' : '已发送' + actions[pending.action] + '请求') + ' · ID ' + pending.row[0],
      )
      // Resuming automatic refresh already takes an immediate sample.
      if (paused) await load()
    } catch (e) {
      setNotice('操作失败 · ' + String(e))
    } finally {
      setStopping(false)
      setPending(undefined)
    }
  }
  const report = sample?.report
  const grid = report?.[section]
  const canStop = sql && section === 'sessions'
  const columns = canStop ? grid?.columns.slice(0, 6) : grid?.columns
  const rows = monitorRows(grid?.rows ?? [], filter, sort)
  const rateNote =
    driver === 'mysql'
      ? '按相邻样本计算。QPS 取 Questions，TPS 仅统计显式提交与回滚。'
      : driver === 'postgres'
        ? '按相邻样本计算。QPS 取语句摘要调用数，TPS 取本库提交与回滚数。'
        : '按相邻样本的 opcounters.query 计算 QPS。'
  return (
    <section className="monitor-panel" aria-label="性能监控">
      <div className="table-tools monitor-tools">
        <Activity />
        <strong title={profile.name}>{profile.name}</strong>
        <small>
          {drivers[driver]}
          {database ? ' / ' + (driver === 'redis' ? 'DB ' : '') + database : ''}
        </small>
        <span className="grow" />
        <small className="monitor-time">
          {sample ? new Date(sample.time).toLocaleTimeString('zh-CN') : '等待采样'}
        </small>
        <select
          aria-label="自动刷新间隔"
          value={interval}
          onChange={(e) => setIntervalSeconds(Number(e.target.value))}
        >
          {[2, 5, 10, 30, 60].map((n) => (
            <option value={n} key={n}>
              每 {n} 秒
            </option>
          ))}
        </select>
        <button className={paused ? 'on' : ''} onClick={() => setPaused(!paused)}>
          {paused ? (
            <>
              <Play />
              继续
            </>
          ) : (
            <>
              <Pause />
              暂停
            </>
          )}
        </button>
        <button className="secondary" disabled={busy || stopping} onClick={() => void load()}>
          <RefreshCw />
          {busy ? '采样中' : '刷新'}
        </button>
      </div>
      {error && (
        <p className="error" role="alert">
          {error}
          {sample ? '，保留上次采样结果。' : ''}
        </p>
      )}
      {notice && (
        <p role="status" className={notice.startsWith('操作失败') ? 'error' : 'success'}>
          {notice}
        </p>
      )}
      {sample && report && (
        <>
          <div className="monitor-overview">
            <div className="monitor-metrics">
              {[...report.metrics, ...sample.rates].map(([key, value]) => (
                <div key={key} title={key === 'TPS' || key === 'QPS' ? rateNote : key}>
                  <small>{key}</small>
                  <strong>{value}</strong>
                </div>
              ))}
            </div>
            {!!sample.rates.length && (
              <p className="note">
                {rateNote} {sample.rates.some((r) => r[1] === '—') ? '需两次有效采样。' : ''}
              </p>
            )}
            {report.warnings.map((text) => (
              <p className="monitor-warning" key={text}>
                {text}
              </p>
            ))}
          </div>
          {driver !== 'sqlite' && (
            <>
              <div className="monitor-nav">
                {(Object.keys(sections) as Section[])
                  .filter((key) => sql || (driver === 'redis' ? key === 'slow' : key !== 'slow'))
                  .map((key) => (
                    <button
                      key={key}
                      aria-pressed={key === section}
                      onClick={() => {
                        setSection(key)
                        setFilter('')
                        setSort(undefined)
                      }}
                    >
                      {driver === 'mongodb' && key === 'sessions'
                        ? '当前操作'
                        : driver === 'redis'
                          ? '慢日志'
                          : sections[key]}{' '}
                      <span>{report[key].columns.length ? report[key].rows.length : '—'}</span>
                    </button>
                  ))}
                <span className="grow" />
                <label>
                  <Search />
                  <input
                    aria-label="筛选监控记录"
                    type="search"
                    placeholder="筛选当前列表"
                    value={filter}
                    onChange={(e) => setFilter(e.target.value)}
                  />
                </label>
              </div>
              {section === 'slow' && report.source && <p className="monitor-source">{report.source}</p>}
              <div className="monitor-grid grid-scroll">
                {columns?.length ? (
                  <table>
                    <thead>
                      <tr>
                        {columns.map((name, index) => (
                          <th
                            key={name}
                            aria-sort={
                              sort?.index === index ? (sort.desc ? 'descending' : 'ascending') : 'none'
                            }
                          >
                            <button
                              onClick={() =>
                                setSort({ index, desc: sort?.index === index ? !sort.desc : true })
                              }
                            >
                              {name}
                              {sort?.index === index ? (
                                sort.desc ? (
                                  <ArrowDown />
                                ) : (
                                  <ArrowUp />
                                )
                              ) : (
                                <ArrowUpDown />
                              )}
                            </button>
                          </th>
                        ))}
                        {canStop && <th className="monitor-control">操作</th>}
                      </tr>
                    </thead>
                    <tbody>
                      {rows.map((row, i) => {
                        const valid = !!(
                          row[0] &&
                          row[1] &&
                          row[5] &&
                          row[6] &&
                          row[5] !== '<insufficient privilege>'
                        )
                        return (
                          <tr key={i}>
                            {columns.map((name, j) => {
                              const value = row[j] ?? '—'
                              return (
                                <td key={name} title={value}>
                                  {name.startsWith('SQL') ? (
                                    <button className="monitor-sql" onClick={() => setDetail(value)}>
                                      {value}
                                    </button>
                                  ) : (
                                    value
                                  )}
                                </td>
                              )
                            })}
                            {canStop && (
                              <td className="monitor-control">
                                {(['cancel', 'terminate'] as const).map((action) => (
                                  <button
                                    key={action}
                                    className="danger"
                                    disabled={
                                      !valid ||
                                      busy ||
                                      !!error ||
                                      stopping ||
                                      (action === 'cancel' && row[4]?.startsWith('idle') === true)
                                    }
                                    onClick={() => setPending({ row, action, confirmed: false })}
                                  >
                                    {actions[action]}
                                  </button>
                                ))}
                              </td>
                            )}
                          </tr>
                        )
                      })}
                    </tbody>
                  </table>
                ) : null}
                {!rows.length && (
                  <p className="empty">
                    {!columns?.length
                      ? '此项暂不可用，请查看上方提示。'
                      : filter
                        ? '没有匹配的记录'
                        : '当前没有记录'}
                  </p>
                )}
              </div>
              <div className="monitor-foot">
                <span>
                  {paused ? '自动刷新已暂停' : '自动刷新'} · 显示 {rows.length} 条
                </span>
                {sql && (
                  <span>
                    {section === 'slow' ? '最多 100 条' : '最多 300 条'} · 点击 SQL 查看文本（最多 2,048
                    字符）
                  </span>
                )}
                {grid?.truncated && <span>结果已截断</span>}
              </div>
            </>
          )}
        </>
      )}
      {detail && (
        <Modal title="SQL 文本" wide close={() => setDetail(undefined)}>
          <pre className="monitor-detail">{detail}</pre>
        </Modal>
      )}
      {pending && (
        <Modal
          title={'确认' + actions[pending.action]}
          close={() => {
            if (!stopping) setPending(undefined)
          }}
        >
          <div className="monitor-confirm">
            <b>
              {profile.name} · {pending.row[2] || '默认库'} · {pending.row[1]} · ID {pending.row[0]}
            </b>
            <pre className="monitor-detail">{pending.row[5]}</pre>
            <p>
              {pending.action === 'terminate'
                ? '将断开该客户端，未提交的事务可能回滚。'
                : '将中断当前语句，应用可能收到错误，事务可能需要回滚。'}
              {demo ? '演示仅修改内存示例。' : ''}
            </p>
            <label className="check">
              <input
                type="checkbox"
                checked={pending.confirmed}
                disabled={stopping}
                onChange={(e) => setPending({ ...pending, confirmed: e.target.checked })}
              />
              我已核对连接、会话和 SQL，确认操作
            </label>
            <div className="actions">
              <span className="grow" />
              <button className="secondary" disabled={stopping} onClick={() => setPending(undefined)}>
                返回
              </button>
              <button
                className="destructive"
                disabled={!pending.confirmed || stopping}
                onClick={() => void stop()}
              >
                {demo ? '确认模拟执行' : '确认执行'}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </section>
  )
}
