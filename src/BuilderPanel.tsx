import { useEffect, useMemo, useState } from 'react'
import { ArrowLeft, FileCode2, ListFilter, Play, Plus, RefreshCw, Table2, X } from 'lucide-react'
import { request } from './api'
import { DataGrid } from './Grid'
import { titleOf, type Grid, type Relation, type Scope } from './model'
import type { Catalog } from './Sidebar'
import { tableId, type Link } from './relations'
import { useColumns, useRelations } from './useRelations'
import {
  joinOptions,
  operators,
  removeJoin,
  type Binding,
  type Field,
  type Group,
  type Join,
  type Order,
  type Prepared,
  type Projection,
  type Rule,
  type SelectPlan,
} from './select'
import './builder.css'

type Props = { target: Scope; catalog: Catalog; toEditor: (binding: Binding) => void }
const fieldId = (f: Field) => JSON.stringify([f.table, f.name])
const replace = <T,>(items: T[], index: number, item: T) => items.map((v, i) => (i === index ? item : v))
const without = <T,>(items: T[], index: number) => items.filter((_, i) => i !== index)
const aggregates = ['COUNT', 'SUM', 'AVG', 'MAX', 'MIN']

function Logic({ label, any, set }: { label: string; any: boolean; set: (any: boolean) => void }) {
  return (
    <select aria-label={label} value={any ? 'OR' : 'AND'} onChange={(e) => set(e.target.value === 'OR')}>
      <option value="AND">全部 AND</option>
      <option value="OR">任一 OR</option>
    </select>
  )
}
function Remove({ title, onClick }: { title: string; onClick: () => void }) {
  return (
    <button className="icon" title={title} onClick={onClick}>
      <X />
    </button>
  )
}
function FieldSelect({
  label,
  value,
  fields,
  sources,
  set,
}: {
  label: string
  value: Field
  fields: Field[]
  sources: Relation[]
  set: (field: Field) => void
}) {
  return (
    <select
      aria-label={label}
      value={fieldId(value)}
      onChange={(e) => set(fields.find((f) => fieldId(f) === e.target.value)!)}
    >
      {fields.map((f) => (
        <option key={fieldId(f)} value={fieldId(f)}>
          t{f.table} · {sources[f.table].name}.{f.name}
        </option>
      ))}
    </select>
  )
}

export function BuilderPanel({ target, catalog, toEditor }: Props) {
  const { tables, links, warning, loading, refresh } = useRelations(target, catalog)
  const [id, setId] = useState(target.table ? tableId(target.table) : '')
  const from = tables.find((t) => tableId(t) === id) ?? tables[0]
  return (
    <div className="rel-panel builder">
      {warning && (
        <div role="alert" className="rel-warning">
          {warning}
        </div>
      )}
      {!from ? (
        <div className="welcome">
          {loading ? '正在读取表目录…' : '当前库没有可用表'}
          <button onClick={refresh}>
            <RefreshCw />
            刷新
          </button>
        </div>
      ) : (
        <Designer
          key={tableId(from)}
          from={from}
          change={setId}
          {...{ target, tables, links, toEditor, refresh, loading }}
        />
      )}
    </div>
  )
}
type DesignProps = Omit<Props, 'catalog'> & {
  tables: Relation[]
  links: Link[]
  from: Relation
  change: (id: string) => void
  refresh: () => void
  loading: boolean
}
function Designer({ target, tables, links, from, change, toEditor, refresh, loading }: DesignProps) {
  const [draft, setDraft] = useState<SelectPlan>({
    from,
    columns: [],
    joins: [],
    groups: [],
    order: [],
    any: false,
    limit: 100,
  })
  const [defaultColumns, setDefault] = useState(true)
  const [candidate, setCandidate] = useState('')
  const [filter, search] = useState('')
  const [compiled, setCompiled] = useState<{ plan: SelectPlan; preview?: Prepared; error?: string }>()
  const [running, run] = useState(false)
  const [failure, fail] = useState('')
  const [result, show] = useState<{ grid: Grid; ms: number }>()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(50)
  const [full, expand] = useState(false)
  // Changing an ON pair or join type does not invalidate table descriptions.
  const joinIds = JSON.stringify(draft.joins.map((j) => tableId(j.table)))
  const sources = useMemo(() => [from, ...draft.joins.map((j) => j.table)], [from, joinIds])
  const details = useColumns(target, sources)
  const fields = useMemo(
    () =>
      sources.flatMap(
        (s, table) => details?.columns.get(tableId(s))?.map((c) => ({ table, name: c.name })) ?? [],
      ),
    [sources, details],
  )
  const available = fields[0]
  const plan = useMemo<SelectPlan>(
    () =>
      defaultColumns
        ? { ...draft, columns: fields.filter((f) => f.table === 0).map((field) => ({ field })) }
        : draft,
    [draft, fields, defaultColumns],
  )
  const { columns, joins, groups, order } = plan
  const selected = new Map(columns.map((c) => [fieldId(c.field), c]))
  const options = useMemo(() => joinOptions(tables, sources, links), [tables, sources, links])
  const preview = compiled?.plan === plan ? compiled.preview : undefined
  const error = compiled?.plan === plan ? compiled.error : ''
  const disabled = !preview || running || loading || !details || !!details.error
  function patch(changes: Partial<SelectPlan>) {
    if (changes.columns) setDefault(false)
    setDraft((prev) => ({ ...prev, ...changes }))
    fail('')
  }
  useEffect(() => {
    if (!details || details.error) return
    if (plan.joins.some((j) => j.on.some((pair) => !pair.column))) {
      setCompiled({ plan, error: '请选择连接列' })
      return
    }
    if (!Number.isInteger(plan.limit) || plan.limit < 1 || plan.limit > 1000) {
      setCompiled({ plan, error: '行数上限应为 1–1000' })
      return
    }
    let stale = false
    const timer = setTimeout(async () => {
      try {
        const preview = await request(target, { kind: 'previewSelect', plan })
        if (!stale) setCompiled({ plan, preview })
      } catch (e) {
        if (!stale) setCompiled({ plan, error: String(e) })
      }
    }, 120)
    return () => {
      stale = true
      clearTimeout(timer)
    }
  }, [plan, details, target])
  async function execute() {
    if (disabled) return
    run(true)
    fail('')
    const start = performance.now()
    try {
      const grid = await request(target, { kind: 'runSelect', plan })
      setPage(1)
      show({ grid, ms: Math.round(performance.now() - start) })
    } catch (e) {
      fail(String(e))
    } finally {
      run(false)
    }
  }
  function join() {
    const suggested = options[Number(candidate.slice(1))]
    const table = tables[Number(candidate.slice(1))]
    const next: Join = candidate.startsWith('m')
      ? { table, left: false, on: [{ source: available, column: '' }] }
      : suggested
    if (next) patch({ joins: [...joins, next] })
    setCandidate('')
  }
  const rule = (): Rule => ({ field: available, op: 'eq', value: '' })
  const addGroup = () => patch({ groups: [...groups, { any: false, rules: [rule()] }] })
  const setGroup = (i: number, g: Group) => patch({ groups: replace(groups, i, g) })
  const updateOrder = (i: number, v: Order) => patch({ order: replace(order, i, v) })
  const updateJoin = (i: number, v: Join) => patch({ joins: replace(joins, i, v) })
  const tableOptions = tables.map((t) => (
    <option key={tableId(t)} value={tableId(t)}>
      {titleOf(t)}
    </option>
  ))
  const projection = (field: Field) => {
    const id = fieldId(field)
    const col = selected.get(id)
    const label = 't' + field.table + '.' + field.name
    const drop = () => columns.filter((c) => fieldId(c.field) !== id)
    return (
      <div key={id} className="builder-column">
        <label title={label}>
          <input
            aria-label={label}
            type="checkbox"
            checked={!!col}
            onChange={() => patch({ columns: col ? drop() : [...columns, { field }] })}
          />
          <span>{field.name}</span>
        </label>
        {col && (
          <select
            aria-label={label + ' 聚合'}
            value={col.aggregate ?? ''}
            onChange={(e) =>
              patch({
                columns: columns.map((c) =>
                  c === col
                    ? { field, aggregate: (e.target.value || undefined) as Projection['aggregate'] }
                    : c,
                ),
              })
            }
          >
            <option value="">原值</option>
            {aggregates.map((a) => (
              <option key={a}>{a}</option>
            ))}
          </select>
        )}
      </div>
    )
  }
  if (result)
    return (
      <>
        <div className="rel-tools" hidden={full}>
          <button onClick={() => show(undefined)}>
            <ArrowLeft />
            返回构建器
          </button>
          <span className="note">
            {titleOf(from)} · {columns.length} 列 · LIMIT {plan.limit}
          </span>
        </div>
        <DataGrid
          grid={result.grid}
          ms={result.ms}
          page={page}
          size={size}
          paginate={(p, s) => {
            setPage(p)
            setSize(s)
          }}
          full={full}
          maximize={() => expand(!full)}
        />
      </>
    )
  return (
    <>
      <div className="rel-tools">
        <label>
          <Table2 />
          主表
          <select
            aria-label="主表"
            value={tableId(from)}
            disabled={running}
            onChange={(e) => change(e.target.value)}
          >
            {tableOptions}
          </select>
        </label>
        <button className="icon" title="刷新表结构" disabled={running || loading} onClick={refresh}>
          <RefreshCw />
        </button>
        <span className="grow" />
        <label>
          行数上限
          <input
            aria-label="行数上限"
            type="number"
            min="1"
            max="1000"
            value={plan.limit || ''}
            onChange={(e) => patch({ limit: Number(e.target.value) })}
          />
        </label>
        <button disabled={disabled} onClick={() => preview && toEditor({ plan, preview })}>
          <FileCode2 />
          填入编辑器
        </button>
        <button disabled={disabled} className="primary" onClick={execute}>
          <Play />
          {running ? '执行中…' : '执行查询'}
        </button>
      </div>
      {(failure || details?.error) && (
        <div role="alert" className="rel-warning">
          {failure || details?.error}
        </div>
      )}
      <fieldset className="builder-body" disabled={running || !details}>
        <div className="builder-fields">
          <div className="builder-heading">
            <h2>输出列 · {columns.length}</h2>
            <span className="grow" />
            <button
              onClick={() =>
                patch({ columns: fields.map((field) => selected.get(fieldId(field)) ?? { field }) })
              }
            >
              全选
            </button>
            <button onClick={() => patch({ columns: [] })}>清空</button>
          </div>
          <input
            type="search"
            aria-label="筛选列"
            placeholder="筛选列名"
            value={filter}
            onChange={(e) => search(e.target.value)}
          />
          {sources.map((s, i) => (
            <div key={i}>
              <div className="builder-table" title={titleOf(s)}>
                t{i} · {titleOf(s)}
              </div>
              {fields
                .filter((f) => f.table === i && f.name.toLowerCase().includes(filter.toLowerCase()))
                .map(projection)}
            </div>
          ))}
        </div>
        <div className="builder-rules">
          <section>
            <div className="builder-heading">
              <h2>
                表连接 <small>JOIN</small>
              </h2>
              <span className="grow" />
              <small>{options.length ? options.length + ' 条外键建议' : '可手动选择连接表'}</small>
            </div>
            {joins.map((j, i) => (
              <div className="builder-group" key={i}>
                <div className="builder-row">
                  <select
                    aria-label="连接类型"
                    value={j.left ? 'left' : 'inner'}
                    onChange={(e) => updateJoin(i, { ...j, left: e.target.value === 'left' })}
                  >
                    <option value="inner">内连接 INNER</option>
                    <option value="left">左连接 LEFT</option>
                  </select>
                  <strong>
                    t{i + 1} · {titleOf(j.table)}
                  </strong>
                  <span className="grow" />
                  <button
                    disabled={!available}
                    onClick={() => updateJoin(i, { ...j, on: [...j.on, { source: available, column: '' }] })}
                  >
                    + 列对
                  </button>
                  <Remove
                    title={i === joins.length - 1 ? '删除连接' : '删除此连接及后续连接'}
                    onClick={() => {
                      patch(removeJoin(plan, i))
                      setCandidate('')
                    }}
                  />
                </div>
                {j.on.map((pair, k) => (
                  <div className="builder-row" key={k}>
                    <FieldSelect
                      label="来源列"
                      value={pair.source}
                      sources={sources}
                      fields={fields.filter((f) => f.table <= i)}
                      set={(source) => updateJoin(i, { ...j, on: replace(j.on, k, { ...pair, source }) })}
                    />
                    <span>=</span>
                    <select
                      aria-label="连接列"
                      value={pair.column}
                      onChange={(e) =>
                        updateJoin(i, { ...j, on: replace(j.on, k, { ...pair, column: e.target.value }) })
                      }
                    >
                      <option value="">请选择连接列</option>
                      {fields
                        .filter((f) => f.table === i + 1)
                        .map((f) => (
                          <option key={f.name} value={f.name}>
                            {j.table.name}.{f.name}
                          </option>
                        ))}
                    </select>
                    {j.on.length > 1 && (
                      <Remove
                        title="删除列对"
                        onClick={() => updateJoin(i, { ...j, on: without(j.on, k) })}
                      />
                    )}
                  </div>
                ))}
              </div>
            ))}
            <div className="builder-row">
              <select
                aria-label="连接表"
                value={candidate || (options.length ? 's0' : '')}
                onChange={(e) => setCandidate(e.target.value)}
              >
                {!options.length && <option value="">选择连接表</option>}
                {!!options.length && (
                  <optgroup label="外键建议">
                    {options.map((o, i) => (
                      <option key={i} value={'s' + i}>
                        外键 · {titleOf(o.table)}　
                        {o.on
                          .map((p) => 't' + p.source.table + '.' + p.source.name + ' = ' + p.column)
                          .join(' AND ')}
                      </option>
                    ))}
                  </optgroup>
                )}
                <optgroup label="手动连接">
                  {tables.map((t, i) => (
                    <option value={'m' + i} key={i}>
                      手动 · {titleOf(t)}
                    </option>
                  ))}
                </optgroup>
              </select>
              <button
                disabled={!available || (!candidate && !options.length) || joins.length >= 16}
                onClick={join}
              >
                <Plus />
                添加连接
              </button>
            </div>
          </section>
          <section>
            <div className="builder-heading">
              <h2>
                筛选条件 <small>WHERE</small>
              </h2>
              <span className="grow" />
              {groups.length > 1 && (
                <>
                  <small>组间</small>
                  <Logic label="组间关系" any={plan.any} set={(any) => patch({ any })} />
                </>
              )}
              <button disabled={!available || groups.length >= 32} onClick={addGroup}>
                <Plus />
                添加条件组
              </button>
            </div>
            {!groups.length && <small>未设置筛选条件</small>}
            {groups.map((g, i) => (
              <div key={i} className="builder-group">
                <div className="builder-row">
                  <small>第 {i + 1} 组</small>
                  <Logic label="组内关系" any={g.any} set={(any) => setGroup(i, { ...g, any })} />
                  <span className="grow" />
                  <button onClick={() => setGroup(i, { ...g, rules: [...g.rules, rule()] })}>
                    <Plus />
                    添加条件
                  </button>
                  <Remove title="删除条件组" onClick={() => patch({ groups: without(groups, i) })} />
                </div>
                {g.rules.map((r, j) => {
                  const edit = (changes: Partial<Rule>) =>
                    setGroup(i, { ...g, rules: replace(g.rules, j, { ...r, ...changes }) })
                  return (
                    <div className="builder-row" key={j}>
                      <FieldSelect
                        label="条件列"
                        value={r.field}
                        fields={fields}
                        sources={sources}
                        set={(field) => edit({ field })}
                      />
                      <select
                        aria-label="运算符"
                        value={r.op}
                        onChange={(e) => edit({ op: e.target.value as Rule['op'] })}
                      >
                        {Object.entries(operators).map(([k, v]) => (
                          <option key={k} value={k}>
                            {v}
                          </option>
                        ))}
                      </select>
                      {r.op !== 'isNull' && r.op !== 'notNull' && (
                        <input
                          aria-label="条件值"
                          placeholder={
                            r.op === 'like' || r.op === 'notLike' ? '例如 %上海%' : '条件值（可为空串）'
                          }
                          value={r.value}
                          onChange={(e) => edit({ value: e.target.value })}
                        />
                      )}
                      {g.rules.length > 1 && (
                        <Remove
                          title="删除条件"
                          onClick={() => setGroup(i, { ...g, rules: without(g.rules, j) })}
                        />
                      )}
                    </div>
                  )
                })}
              </div>
            ))}
          </section>
          <section>
            <div className="builder-heading">
              <h2>
                排序 <small>ORDER BY</small>
              </h2>
              <span className="grow" />
              <button
                disabled={!available || order.length >= 64}
                onClick={() =>
                  patch({ order: [...order, { field: columns[0]?.field ?? available, desc: false }] })
                }
              >
                <Plus />
                添加排序
              </button>
            </div>
            {order.map((o, i) => (
              <div className="builder-row" key={i}>
                <FieldSelect
                  label="排序列"
                  value={o.field}
                  fields={fields}
                  sources={sources}
                  set={(field) => updateOrder(i, { ...o, field })}
                />
                <select
                  aria-label="排序方向"
                  value={o.desc ? 'DESC' : 'ASC'}
                  onChange={(e) => updateOrder(i, { ...o, desc: e.target.value === 'DESC' })}
                >
                  <option value="ASC">升序 ASC</option>
                  <option value="DESC">降序 DESC</option>
                </select>
                <Remove title="删除排序" onClick={() => patch({ order: without(order, i) })} />
              </div>
            ))}
            <small>选择聚合函数后，其他输出列自动参与 GROUP BY。</small>
          </section>
        </div>
      </fieldset>
      <div className="builder-preview">
        <div className="builder-heading">
          <ListFilter />
          <h2>SQL 预览</h2>
          <span className="grow" />
          <small>{preview?.params.length ?? 0} 个绑定参数</small>
        </div>
        {preview ? (
          <>
            <pre>{preview.sql}</pre>
            {!!preview.params.length && <code>参数　{JSON.stringify(preview.params)}</code>}
          </>
        ) : (
          <p className="rel-warning">
            {error || (!details ? '正在加载列…' : details.error ? '请刷新表结构' : '正在生成 SQL…')}
          </p>
        )}
      </div>
    </>
  )
}
