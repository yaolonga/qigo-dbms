import type { Profile, Target } from './model'

export type LogEntry = Target & { sql: string; time: string; ok: boolean; ms: number }
export type HistoryStatus = 'all' | 'success' | 'failure'
export type HistorySort = 'recent' | 'timeAsc' | 'timeDesc' | 'durationAsc' | 'durationDesc'

type HistoryFilter = { keyword?: string; status?: HistoryStatus; sort?: HistorySort }
type HistoryRow = { entry: LogEntry; index: number; name?: string; ms: number | null }

const clock = new Intl.Collator('zh-CN', { numeric: true })

export function filterHistory(
  history: readonly LogEntry[],
  profiles: readonly Pick<Profile, 'id' | 'name'>[],
  { keyword = '', status = 'all', sort = 'recent' }: HistoryFilter = {},
) {
  const needle = keyword.trim().toLowerCase()
  const names = new Map(profiles.map((p) => [p.id, p.name]))
  const counts = { all: history.length, success: 0, failure: 0 }
  const rows: HistoryRow[] = []

  for (const [index, entry] of history.entries()) {
    const result = entry.ok ? 'success' : 'failure'
    counts[result]++
    if (status !== 'all' && status !== result) continue
    const name = names.get(entry.id)
    if (needle && !entry.sql.toLowerCase().includes(needle) && !name?.toLowerCase().includes(needle)) continue
    const ms = Number.isFinite(entry.ms) && entry.ms >= 0 ? entry.ms : null
    rows.push({ entry, index, name, ms })
  }

  // 记录按完成顺序倒序写入。time 没有日期，只有显式按时刻排序时才比较它。
  if (sort === 'timeAsc' || sort === 'timeDesc') {
    const direction = sort === 'timeAsc' ? 1 : -1
    rows.sort((a, b) => direction * clock.compare(a.entry.time, b.entry.time))
  } else if (sort === 'durationAsc' || sort === 'durationDesc') {
    rows.sort((a, b) => {
      if (a.ms === null) return b.ms === null ? 0 : 1
      if (b.ms === null) return -1
      return sort === 'durationAsc' ? a.ms - b.ms : b.ms - a.ms
    })
  }

  return { rows, counts }
}
