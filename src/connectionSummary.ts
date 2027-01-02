import { connectionKinds, kindLabels } from './connectionSearch.ts'
import type { Profile } from './model.ts'

// 搜索可识别的种类多于当前能保存的驱动，其他标识统一放进未知项。
type Connection = Omit<Profile, 'driver'> & { driver: string }
type Kind = keyof typeof kindLabels | 'unknown'
export type SummaryFilter = 'recent' | 'incomplete' | 'missingPassword' | 'unknownPassword'

const emptyCounts = Object.fromEntries([...connectionKinds, 'unknown'].map((key) => [key, 0])) as Record<
  Kind,
  number
>

function issuesFor(p: Connection, kind: Kind) {
  const issues: string[] = []
  if (!p.id?.trim()) issues.push('连接 ID')
  if (!p.name?.trim()) issues.push('名称')
  if (kind === 'unknown') {
    issues.push('未知种类')
  } else if (kind === 'sqlite') {
    if (!p.database?.trim() || p.database.trim() === ':memory:') issues.push('文件路径')
  } else {
    if (!p.host?.trim() || /[@/]/.test(p.host)) issues.push('主机')
    if (!Number.isInteger(p.port) || p.port < 1 || p.port > 65535) issues.push('端口')
    if (kind !== 'redis' && kind !== 'mongodb' && !p.user?.trim()) issues.push('用户名')
  }
  return issues
}

// Profile 不含密码。只接受独立的有无标志，缺少标志不能推断为未填。
export function summarizeConnections(
  profiles: readonly Connection[],
  passwordStatus?: ReadonlyMap<string, boolean>,
) {
  const byKind = { ...emptyCounts }
  const ids = new Set<string>()
  const incomplete = new Map<string, string[]>()
  const missingPassword = new Set<string>()
  const unknownPassword = new Set<string>()
  for (const p of profiles) {
    const kind = Object.hasOwn(kindLabels, p.driver) ? (p.driver as Kind) : 'unknown'
    byKind[kind]++
    ids.add(p.id)
    const issues = issuesFor(p, kind)
    if (issues.length) incomplete.set(p.id, issues)
    if (kind === 'sqlite' || kind === 'unknown') continue
    const present = passwordStatus?.get(p.id)
    if (present === false) missingPassword.add(p.id)
    else if (present !== true) unknownPassword.add(p.id)
  }
  return { total: profiles.length, byKind, ids, incomplete, missingPassword, unknownPassword }
}

// 按选择顺序去重。删除的连接不保留记录，更名不改变顺序。
export function recentConnections(
  ids: ReadonlySet<string>,
  previous: ReadonlySet<string>,
  selected?: string,
) {
  const recent = new Set<string>()
  if (selected && ids.has(selected)) recent.add(selected)
  for (const id of previous) if (ids.has(id)) recent.add(id)
  return recent
}

export type ConnectionSummary = ReturnType<typeof summarizeConnections> & { recent: ReadonlySet<string> }

// 直接复用搜索行，保留匹配的库表路径。只有最近使用清单覆盖名称排序。
export function intersectSummary<T extends { profile: Pick<Profile, 'id'> }>(
  rows: readonly T[],
  summary: ConnectionSummary,
) {
  const matches: Record<SummaryFilter, T[]> = {
    recent: [],
    incomplete: [],
    missingPassword: [],
    unknownPassword: [],
  }
  const recent = new Map<string, T>()
  for (const row of rows) {
    const { id } = row.profile
    if (summary.recent.has(id)) recent.set(id, row)
    if (summary.incomplete.has(id)) matches.incomplete.push(row)
    if (summary.missingPassword.has(id)) matches.missingPassword.push(row)
    if (summary.unknownPassword.has(id)) matches.unknownPassword.push(row)
  }
  for (const id of summary.recent) {
    const row = recent.get(id)
    if (row) matches.recent.push(row)
  }
  return matches
}
