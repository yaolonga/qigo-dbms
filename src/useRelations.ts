import { useEffect, useMemo, useState } from 'react'
import { request } from './api'
import { dbKey, type Relation, type Target } from './model'
import type { Catalog } from './Sidebar'
import { appendKeys, tableId, type Columns, type Link } from './relations'

const empty: Relation[] = []
export function useRelations(target: Target, catalog: Catalog) {
  const key = dbKey(target)
  const tables = catalog.tables[key]
  const [links, setLinks] = useState<Link[]>([])
  const [warning, warn] = useState('')
  const [pending, setPending] = useState(true)
  useEffect(() => {
    if (!tables && !catalog.busy[key]) void catalog.load(target, true)
  }, [key])
  useEffect(() => {
    let stale = false
    async function load() {
      const all = new Map<string, Link>()
      let offset = 0
      for (;;) {
        const page = await request(target, { kind: 'foreignKeys', offset })
        if (stale) return
        appendKeys(all, page.rows)
        if (!page.truncated) break
        offset += page.rows.length
        if (!page.rows.length || offset >= 50000) throw Error('外键超过 5 万列，暂不显示关系')
      }
      setLinks([...all.values()])
    }
    setPending(true)
    warn('')
    setLinks([])
    if (tables)
      void load()
        .catch((e) => {
          if (!stale) warn('外键读取失败 · ' + String(e))
        })
        .finally(() => {
          if (!stale) setPending(false)
        })
    return () => {
      stale = true
    }
  }, [key, tables])
  return {
    tables: tables ?? empty,
    links,
    loading: !!catalog.busy[key] || (pending && !catalog.errors[key]),
    warning: catalog.errors[key] || warning,
    refresh: () => catalog.load(target, true),
  }
}

// Queue a bounded number of describes. Changing page stops scheduling the rest.
export function useColumns(target: Target, tables: Relation[]) {
  const [result, setResult] = useState<{ tables: Relation[]; columns: Columns; error: string }>()
  useEffect(() => {
    let stale = false,
      next = 0
    const columns: Columns = new Map()
    const errors: string[] = []
    async function read() {
      while (!stale && next < tables.length) {
        const table = tables[next++]
        try {
          const value = await request(target, { kind: 'describe', table })
          columns.set(tableId(table), value.columns)
        } catch (e) {
          errors.push(table.name + ' · ' + String(e))
        }
      }
    }
    void Promise.all(Array.from({ length: Math.min(4, tables.length) }, read)).then(() => {
      if (!stale) setResult({ tables, columns, error: errors.join(' / ') })
    })
    return () => {
      stale = true
    }
  }, [target.id, target.database, tables])
  return useMemo(() => (result?.tables === tables ? result : undefined), [result, tables])
}
