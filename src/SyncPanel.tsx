import { useEffect, useState } from 'react'
import {
  ArrowLeft,
  ArrowLeftRight,
  CheckCircle2,
  Database,
  FileCode2,
  GitCompareArrows,
  Play,
  RefreshCw,
  TriangleAlert,
} from 'lucide-react'
import { demo } from './api'
import {
  dbKey,
  drivers,
  initialDb,
  titleOf,
  type Profile,
  type Relation,
  type Scope,
  type Target,
} from './model'
import type { Catalog } from './Sidebar'
import { DriverIcon, Modal } from './ui'
import type { Preview, Progress } from './transfer'
import { scriptFor, synchronize, type Side, type Comparison, type Report, type RowDiff } from './sync'
import './sync.css'

const tableKey = (t?: Relation) => (t ? JSON.stringify([t.schema, t.name]) : '')
const pageSize = 60
type Props = { scope: Scope; profiles: Profile[]; catalog: Catalog; refresh: (target: Target) => void }

function Endpoint({
  label,
  profiles,
  catalog,
  value,
  set,
  data,
  disabled,
}: {
  label: string
  profiles: Profile[]
  catalog: Catalog
  value: Side
  set: (s: Side) => void
  data: boolean
  disabled: boolean
}) {
  const key = dbKey(value)
  const dbs = catalog.dbs[value.id] ?? []
  const tables = (catalog.tables[key] ?? []).filter((t) => !t.view)
  const error = catalog.errors[value.id] || (data && catalog.errors[key])
  useEffect(() => {
    if (!catalog.dbs[value.id] && !catalog.busy[value.id]) void catalog.load({ ...value, database: '' })
  }, [value.id])
  useEffect(() => {
    if (data && value.database && !catalog.tables[key] && !catalog.busy[key]) void catalog.load(value, true)
  }, [data, key])
  return (
    <div className="sync-side">
      <div className="sync-line">
        <DriverIcon driver={value.driver} size={16} />
        <b>{label}</b>
        <small>{drivers[value.driver]}</small>
        <button
          className="icon"
          title={'刷新' + label + '目录'}
          disabled={disabled}
          onClick={() => {
            set(value)
            void catalog.load({ ...value, database: '' })
            if (data && value.database) void catalog.load(value, true)
          }}
        >
          <RefreshCw />
        </button>
      </div>
      <div className="sync-fields">
        <select
          aria-label={label + '连接'}
          disabled={disabled}
          value={value.id}
          onChange={(e) => {
            const p = profiles.find((p) => p.id === e.target.value)!
            set({ id: p.id, database: initialDb(p), driver: p.driver })
          }}
        >
          {profiles.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name} · {drivers[p.driver]}
            </option>
          ))}
        </select>
        <select
          aria-label={label + '库'}
          disabled={disabled}
          value={value.database}
          onChange={(e) => set({ ...value, database: e.target.value, table: undefined })}
        >
          <option value="">选择数据库</option>
          {[...new Set([...dbs, value.database])].filter(Boolean).map((n) => (
            <option key={n}>{n}</option>
          ))}
        </select>
        {data && (
          <select
            aria-label={label + '表'}
            disabled={disabled}
            value={tableKey(value.table)}
            onChange={(e) => set({ ...value, table: tables.find((t) => tableKey(t) === e.target.value) })}
          >
            <option value="">选择表</option>
            {tables.map((t) => (
              <option key={tableKey(t)} value={tableKey(t)}>
                {titleOf(t)}
              </option>
            ))}
          </select>
        )}
      </div>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </div>
  )
}

function Pages({ page, set, count }: { page: number; set: (n: number) => void; count: number }) {
  return count > pageSize ? (
    <div className="sync-line">
      <button disabled={!page} onClick={() => set(page - 1)}>
        上一页
      </button>
      <small>
        {page + 1} / {Math.ceil(count / pageSize)}
      </small>
      <button disabled={(page + 1) * pageSize >= count} onClick={() => set(page + 1)}>
        下一页
      </button>
    </div>
  ) : null
}

function Changes({
  result,
  preview,
  selected,
  select,
}: {
  result: Comparison
  preview: (sql: string) => void
  selected: Set<number>
  select: (s: Set<number>) => void
}) {
  const [kind, filter] = useState('全部')
  const [search, find] = useState('')
  const [page, setPage] = useState(0)
  const all = result.differences
  const available = new Set(all.filter((d) => d.steps.length).map((d) => d.group))
  const shown = all.filter(
    (d) =>
      (kind === '全部' || d.kind === kind) &&
      [d.name, d.table, d.object].some((s) => s.toLowerCase().includes(search.trim().toLowerCase())),
  )
  const chosen = all.filter((d) => selected.has(d.group))
  return (
    <>
      {!!result.notes.length && (
        <details className="sync-warning" open>
          <summary>跨方言类型映射 · 请核对目标定义</summary>
          <div>
            {result.notes.map((s) => (
              <span key={s}>{s}</span>
            ))}
          </div>
        </details>
      )}
      <div className="sync-line sync-filter">
        {['全部', '新增', '变更', '删除'].map((k) => (
          <button
            key={k}
            aria-pressed={kind === k}
            onClick={() => {
              filter(k)
              setPage(0)
            }}
          >
            {k} {k === '全部' ? all.length : all.filter((d) => d.kind === k).length}
          </button>
        ))}
        <input
          type="search"
          aria-label="筛选差异"
          placeholder="搜索表、列或对象"
          value={search}
          onChange={(e) => {
            find(e.target.value)
            setPage(0)
          }}
        />
        <span className="grow" />
        <Pages count={shown.length} page={page} set={setPage} />
      </div>
      <div className="sync-list">
        <div className="sync-diff sync-labels">
          <span>同步</span>
          <span>分类</span>
          <span>对象</span>
          <span>目标现状</span>
          <span>同步后（源）</span>
        </div>
        {shown.slice(page * pageSize, (page + 1) * pageSize).map((d, i) => (
          <div className="sync-diff" key={i}>
            <input
              type="checkbox"
              aria-label={[d.kind, d.object, d.table, d.name].join(' ').trim()}
              disabled={!available.has(d.group)}
              checked={selected.has(d.group)}
              onChange={(e) => {
                const next = new Set(selected)
                if (e.target.checked) next.add(d.group)
                else next.delete(d.group)
                select(next)
              }}
            />
            <span data-change={d.kind}>{d.kind}</span>
            <span>
              <small>{d.object}</small> {d.table} {d.name}
            </span>
            <code>{d.before || '—'}</code>
            <code>{d.after || '—'}</code>
            {d.warning && <small className="sync-alert">{d.warning}</small>}
          </div>
        ))}
        {!shown.length && (
          <p className="sync-empty">{all.length ? '没有匹配的差异' : '两库可比对的结构一致'}</p>
        )}
      </div>
      <div className="sync-actions sync-line">
        <button
          onClick={() => select(new Set(all.filter((d) => !d.risky && d.steps.length).map((d) => d.group)))}
        >
          恢复默认
        </button>
        <button onClick={() => select(new Set())}>清空选择</button>
        <span className="grow" />
        <small>
          已选 {chosen.length} 项 · 含风险 {chosen.filter((d) => d.risky).length} 项
        </small>
        <button
          className="primary"
          disabled={!selected.size}
          onClick={() => preview(scriptFor(all, selected))}
        >
          <FileCode2 />
          生成同步脚本
        </button>
      </div>
    </>
  )
}

function Rows({
  diff,
  remove,
  setRemove,
  confirm,
}: {
  diff: RowDiff
  remove: boolean
  setRemove: (b: boolean) => void
  confirm: () => void
}) {
  const [showSQL, setSQL] = useState(false)
  const keyed = !!diff.keys.length
  const total = diff.inserts + diff.updates + (remove ? diff.deletes : 0)
  const format = (row: (string | null)[] | null) =>
    row
      ? row.map((v, i) => diff.columns[i] + ' = ' + (v === null ? 'NULL' : JSON.stringify(v))).join('  ·  ')
      : '—'
  return (
    <>
      <div className="sync-line sync-counts">
        <b data-change="新增">新增 {diff.inserts}</b>
        <b data-change="更新">更新 {diff.updates}</b>
        <b data-change="删除">删除 {diff.deletes}</b>
        <span className="grow" />
        {keyed && (
          <button aria-pressed={showSQL} onClick={() => setSQL(!showSQL)}>
            <FileCode2 />
            {showSQL ? '行差异抽样' : '预览参数化 SQL'}
          </button>
        )}
      </div>
      <p className={keyed ? 'sync-hint' : 'sync-warning'}>
        {keyed
          ? '主键 ' +
            diff.keys.join(' + ') +
            ' · 每类最多 5 条样本，单值最多 128 个字符。' +
            (showSQL ? '插入按批合并，更新和删除按完整主键绑定。' : '')
          : '无主键表仅支持最多 1,000 行全量比对。按整行及重复次数计数，无法识别更新，禁止执行。'}
      </p>
      <div className="sync-list">
        <div className="sync-row sync-labels">
          <span>操作</span>
          <span>{showSQL ? 'SQL 模板' : '目标现状'}</span>
          <span>{showSQL ? '样本参数' : '同步后（源）'}</span>
        </div>
        {diff.samples
          .filter((s) => !showSQL || s.kind !== '删除' || remove)
          .map((s, i) => (
            <div key={i} className="sync-row">
              <span data-change={s.kind}>{s.kind}</span>
              <code>{showSQL ? s.sql : format(s.before)}</code>
              <code>{showSQL ? JSON.stringify(s.params) : format(s.after)}</code>
            </div>
          ))}
        {(!diff.samples.length || (showSQL && !total)) && (
          <p className="sync-empty">{diff.samples.length ? '删除未勾选，没有待执行语句' : '两表记录一致'}</p>
        )}
      </div>
      <div className="sync-actions sync-line">
        <label className="sync-line sync-alert">
          <input
            type="checkbox"
            disabled={!keyed || !diff.deletes}
            checked={remove}
            onChange={(e) => setRemove(e.target.checked)}
          />
          删除目标独有行（{diff.deletes}）
        </label>
        <span className="grow" />
        <small>单事务 · 每批最多 100 行</small>
        <button className="primary" disabled={!keyed || !total} onClick={confirm}>
          <Play />
          执行同步（{total}）
        </button>
      </div>
    </>
  )
}

function Results({ report }: { report: Report }) {
  const failed = report.statements.some((s) => !s.ok)
  const [page, setPage] = useState(failed ? Math.floor((report.statements.length - 1) / pageSize) : 0)
  return (
    <>
      <div className={'sync-line sync-counts ' + (failed ? 'error' : 'ok')} role="status">
        {failed ? <TriangleAlert /> : <CheckCircle2 />}
        <strong>执行报告</strong>
        {report.message}
        <span className="grow" />
        <Pages count={report.statements.length} page={page} set={setPage} />
      </div>
      <div className="sync-list">
        {report.statements.slice(page * pageSize, (page + 1) * pageSize).map((s, i) => (
          <div className="sync-result" key={i}>
            <small>#{page * pageSize + i + 1}</small>
            <code>{s.sql}</code>
            <span className={s.ok ? 'ok' : 'error'}>{s.message}</span>
          </div>
        ))}
      </div>
    </>
  )
}

export function SyncPanel({ scope, profiles, catalog, refresh }: Props) {
  const choices = profiles.filter((p) => !['redis', 'mongodb'].includes(p.driver))
  const current = choices.find((p) => p.id === scope.id)!
  const [source, setSource] = useState<Side>({
    id: scope.id,
    database: scope.database,
    driver: current.driver,
    table: scope.table?.view ? undefined : scope.table,
  })
  const [target, setTarget] = useState<Side>({
    id: scope.id,
    database:
      demo && scope.id === 'shop' ? (scope.database === 'report_db' ? initialDb(current) : 'report_db') : '',
    driver: current.driver,
  })
  const [data, mode] = useState(false)
  const [limit, setLimit] = useState('1000')
  const [comparison, setComparison] = useState<Comparison>()
  const [selected, select] = useState(new Set<number>())
  const [rows, setRows] = useState<RowDiff>()
  const [sql, setSql] = useState<string>()
  const [remove, setRemove] = useState(false)
  const [check, review] = useState<Preview | 'data'>()
  const [ack, accept] = useState(false)
  const [report, setReport] = useState<Report>()
  const [busy, setBusy] = useState('')
  const [progress, update] = useState<Progress>()
  const [error, setError] = useState('')
  const tables = (s: Side) => catalog.tables[dbKey(s)]?.filter((t) => !t.view) ?? []
  const left = tables(source)
  const right = tables(target)
  const from = {
    ...source,
    table: source.table
      ? left.find((t) => tableKey(t) === tableKey(source.table))
      : (left.find((t) => t.name === 'orders') ?? left[0]),
  }
  const to = {
    ...target,
    table: target.table
      ? right.find((t) => tableKey(t) === tableKey(target.table))
      : (right.find((t) => tableKey(t) === tableKey(from.table)) ??
        right.find((t) => t.name === from.table?.name && (!t.schema || t.schema === 'public'))),
  }
  const same = dbKey(source) === dbKey(target)
  const cross = source.driver !== target.driver
  const max = demo ? 1000 : 10000
  const valid = Number.isInteger(+limit) && +limit >= 1 && +limit <= max
  const ready = source.database && target.database && !same && (!data || (from.table && to.table && valid))
  const destination =
    choices.find((p) => p.id === target.id)!.name +
    ' / ' +
    target.database +
    (data && (target.table || to.table) ? ' / ' + titleOf(target.table ?? to.table!) : '')
  function reset() {
    setComparison(undefined)
    setRows(undefined)
    setReport(undefined)
    setError('')
    setSql(undefined)
    setRemove(false)
    review(undefined)
    accept(false)
  }
  async function run(label: string, job: () => Promise<void>) {
    setBusy(label)
    setError('')
    update(undefined)
    try {
      await job()
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy('')
    }
  }
  function compare() {
    reset()
    void run('正在对比', async () => {
      if (data) {
        setSource(from)
        setTarget(to)
        setRows(await synchronize(from, to, { kind: 'rows', limit: +limit }, update))
      } else {
        const result = await synchronize(source, target, { kind: 'schema' }, update)
        setComparison(result)
        select(new Set(result.differences.filter((d) => !d.risky && d.steps.length).map((d) => d.group)))
      }
    })
  }
  function execute() {
    if (!check || !ack) return
    review(undefined)
    accept(false)
    void run('正在执行', async () => {
      const result =
        check === 'data'
          ? await synchronize(
              source,
              target,
              { kind: 'apply', limit: +limit, version: rows!.version, delete: remove, confirmed: true },
              update,
            )
          : await synchronize(source, target, { kind: 'execute', sql: sql!, confirmed: true }, update)
      setReport(result)
      if (!demo) refresh(target)
    })
  }
  const shared = { profiles: choices, catalog, data, disabled: !!busy }
  return (
    <section className="sync-panel rel-panel">
      <div className="sync-line sync-top">
        <button
          disabled={!!busy}
          aria-pressed={!data}
          onClick={() => {
            if (data) {
              reset()
              mode(false)
            }
          }}
        >
          <GitCompareArrows />
          结构对比
        </button>
        <button
          disabled={!!busy}
          aria-pressed={data}
          onClick={() => {
            if (!data) {
              reset()
              mode(true)
            }
          }}
        >
          <Database />
          数据同步
        </button>
        <span className="grow" />
        {demo && <small className="sync-alert">演示模式 · 仅模拟执行</small>}
      </div>
      <div className="sync-sides">
        <Endpoint
          {...shared}
          label="源"
          value={data ? from : source}
          set={(s) => {
            reset()
            setSource(s)
            setTarget({ ...target, table: undefined })
          }}
        />
        <button
          className="icon"
          disabled={!!busy}
          title="交换源和目标"
          onClick={() => {
            reset()
            setSource(data ? to : target)
            setTarget(data ? from : source)
          }}
        >
          <ArrowLeftRight />
        </button>
        <Endpoint
          {...shared}
          label="目标"
          value={data ? to : target}
          set={(s) => {
            reset()
            setTarget(s)
          }}
        />
      </div>
      <div className="sync-line sync-go">
        {data && (
          <label>
            每表上限{' '}
            <input
              type="number"
              min="1"
              max={max}
              disabled={!!busy}
              value={limit}
              onChange={(e) => {
                reset()
                setLimit(e.target.value)
              }}
            />
          </label>
        )}
        <small className={same || cross || (data && !valid) ? 'sync-alert' : ''}>
          {same
            ? '源和目标不能是同一个库'
            : data && !valid
              ? '行数上限应为 1–' + max
              : cross
                ? '跨方言 · 请核对类型、精度及默认值'
                : data
                  ? '超限停止 · 无主键仅比对，最多 1,000 行'
                  : '源 → 目标 · 仅修改目标库，删除和变更默认关闭'}
        </small>
        <span className="grow" />
        <button className="primary" disabled={!!busy || !ready} onClick={compare}>
          <GitCompareArrows />
          {report || comparison || rows ? '重新对比' : data ? '比对数据' : '开始对比'}
        </button>
      </div>
      {error && (
        <p role="alert" className="sync-warning error">
          {error}
        </p>
      )}
      {report ? (
        <Results report={report} />
      ) : sql !== undefined ? (
        <>
          <div className="sync-line sync-counts">
            <button
              disabled={!!busy}
              onClick={() => {
                setSql(undefined)
                setError('')
              }}
            >
              <ArrowLeft />
              返回差异
            </button>
            <h3>同步脚本预览</h3>
            <small>可编辑 · {destination}</small>
          </div>
          <textarea
            aria-label="同步 SQL"
            spellCheck={false}
            disabled={!!busy}
            value={sql}
            onChange={(e) => {
              setSql(e.target.value)
              setError('')
            }}
          />
          <div className="sync-actions sync-line">
            <small>执行前逐条检查风险，失败即停止。已执行的语句可能已提交。</small>
            <span className="grow" />
            <button
              className="primary"
              disabled={!!busy || !sql.trim()}
              onClick={() =>
                void run('正在检查脚本', async () =>
                  review(await synchronize(source, target, { kind: 'inspect', sql }, update)),
                )
              }
            >
              <Play />
              检查并执行
            </button>
          </div>
        </>
      ) : comparison ? (
        <Changes result={comparison} selected={selected} select={select} preview={setSql} />
      ) : rows ? (
        <Rows diff={rows} remove={remove} setRemove={setRemove} confirm={() => review('data')} />
      ) : (
        !busy && (
          <div className="sync-empty">
            <GitCompareArrows />
            <h3>{data ? '按主键比对两表记录' : '对比两个数据库的结构'}</h3>
            <p>
              {data
                ? '按列名匹配，先看新增、更新和删除样本，再确认写入。'
                : '查看表、列、主键、索引与外键的差异，勾选后生成目标库 SQL。'}
            </p>
          </div>
        )
      )}
      {busy && (
        <Modal title={busy} close={() => {}}>
          <p>{progress?.table || destination}</p>
          <progress max={progress?.tables || 1} value={progress?.tables ? progress.rows : undefined} />
          {progress?.tables ? (
            <small>
              已处理 {progress.rows} / {progress.tables}
            </small>
          ) : null}
        </Modal>
      )}
      {check && (
        <Modal
          title={data ? '确认数据同步' : '确认执行脚本'}
          close={() => {
            review(undefined)
            accept(false)
          }}
          wide
        >
          <div className="sync-confirm">
            <h3>
              <TriangleAlert />
              目标 · {destination}
            </h3>
            {check === 'data' ? (
              <>
                <p>
                  新增 {rows!.inserts} 行，更新 {rows!.updates} 行，删除 {remove ? rows!.deletes : 0} 行。
                  {!remove && '保留所有目标独有行。'}
                </p>
                <p>只同步同名普通列。将重新比对并在单个事务内写入。请留意外键级联、触发器和自增序列。</p>
              </>
            ) : (
              <>
                <p>
                  共 {check.statements} 条 SQL，风险语句 {check.risks} 条。执行中止时之前的语句可能已提交。
                </p>
                <div>
                  {check.warnings.map((w) => (
                    <p className="sync-alert" key={w}>
                      {w}
                    </p>
                  ))}
                </div>
              </>
            )}
            <label className="sync-line">
              <input type="checkbox" checked={ack} onChange={(e) => accept(e.target.checked)} />
              {data
                ? remove
                  ? '确认写入并删除目标独有行'
                  : '确认覆盖目标表中的差异数据'
                : '已核对完整脚本和目标库，确认其中的结构变更及删除风险'}
            </label>
            <div className="sync-line">
              <span className="grow" />
              <button
                onClick={() => {
                  review(undefined)
                  accept(false)
                }}
              >
                取消
              </button>
              <button className="destructive" disabled={!ack} onClick={execute}>
                {demo ? '确认模拟执行' : '确认执行'}
              </button>
            </div>
          </div>
        </Modal>
      )}
    </section>
  )
}
