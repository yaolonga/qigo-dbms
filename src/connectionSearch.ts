import { dbKey, drivers, titleOf, type Profile, type Relation } from './model.ts'

// 与 db-core 的 DatabaseKind 标识一致。这里只描述搜索种类，不扩展连接驱动。
export const kindLabels = {
  ...drivers,
  dm: '达梦 DM',
  kingbasees: '人大金仓 KingbaseES',
  opengauss: 'openGauss',
  gaussdb: 'GaussDB',
  oceanbase: 'OceanBase',
  tidb: 'TiDB',
}
type Kind = keyof typeof kindLabels
export type KindFilter = 'all' | Kind
export type NameSort = 'asc' | 'desc'
export const connectionKinds = Object.keys(kindLabels) as Kind[]
const emptyCounts = Object.fromEntries(connectionKinds.map((key) => [key, 0])) as Record<Kind, number>

const aliases: Partial<Record<Kind, string>> = {
  dm: 'DM8',
  opengauss: '开源高斯',
  gaussdb: '华为高斯 高斯数据库',
}
const names = new Intl.Collator('zh-CN', { numeric: true, sensitivity: 'base' })

type Connection = Pick<Profile, 'id' | 'name' | 'host'> & { driver: Kind }
type Indexed<T> = { profile: T; text: string }
type Catalog = {
  dbs: Readonly<Record<string, readonly string[]>>
  tables: Readonly<Record<string, readonly Relation[]>>
  errors: Readonly<Record<string, string>>
}
// 省略下一级匹配列表表示本级已满足所有关键词，沿用原树的子节点和展开状态。
type DatabaseMatch = { database: string; relations?: Relation[] }
type ConnectionMatch<T> = { profile: T; databases?: DatabaseMatch[] }

export function indexConnections<T extends Connection>(
  profiles: readonly T[],
  sort: NameSort = 'asc',
): Indexed<T>[] {
  const direction = sort === 'asc' ? 1 : -1
  return profiles
    .map((profile) => {
      const { name, host, driver } = profile
      const text = [name, host, kindLabels[driver], aliases[driver]].join(' ').toLowerCase()
      return { profile, text }
    })
    .sort((a, b) => direction * names.compare(a.profile.name, b.profile.name))
}

function matchDatabases(id: string, terms: string[], catalog: Catalog) {
  const matches: DatabaseMatch[] = []
  for (const database of catalog.dbs[id]) {
    const name = database.toLowerCase()
    const remaining = terms.filter((term) => !name.includes(term))
    if (!remaining.length) {
      matches.push({ database })
      continue
    }
    const key = dbKey({ id, database })
    if (catalog.errors[key]) continue
    const relations = catalog.tables[key]?.filter((relation) => {
      const title = titleOf(relation).toLowerCase()
      return remaining.every((term) => title.includes(term))
    })
    if (relations?.length) matches.push({ database, relations })
  }
  return matches
}

export function searchConnections<T extends Connection>(
  index: readonly Indexed<T>[],
  { keyword = '', kind = 'all' }: { keyword?: string; kind?: KindFilter } = {},
  catalog?: Catalog,
) {
  const terms = [...new Set(keyword.toLowerCase().match(/\S+/gu))]
  const counts = { all: 0, ...emptyCounts }
  const rows: ConnectionMatch<T>[] = []
  for (const { profile, text } of index) {
    let databases: DatabaseMatch[] | undefined
    if (terms.length && !terms.every((term) => text.includes(term))) {
      if (!catalog?.dbs[profile.id]?.length || catalog.errors[profile.id]) continue
      const remaining = terms.filter((term) => !text.includes(term))
      databases = matchDatabases(profile.id, remaining, catalog)
      if (!databases.length) continue
    }
    // 先统计同一关键词下各选项的连接数，再应用种类筛选。
    counts.all++
    counts[profile.driver]++
    if (kind === 'all' || profile.driver === kind) rows.push({ profile, databases })
  }
  return { rows, counts }
}
