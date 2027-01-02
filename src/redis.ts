import type { Profile } from './model'

export type RedisMode =
  { mode: 'cluster'; nodes: string[] } | { mode: 'sentinel'; nodes: string[]; master: string }
export type RedisTopology = {
  nodes: {
    address: string
    role: 'master' | 'replica' | 'sentinel' | 'standalone'
    primary: string | null
    slots: [number, number][]
  }[]
  warnings: string[]
}
export const modeLabel = { standalone: '单机', cluster: '集群', sentinel: '哨兵' }

export function redisProfile(form: Profile): Profile {
  const redis = form.redis
  if (!Number.isInteger(form.db_index ?? 0) || (form.db_index ?? 0) < 0 || form.db_index > 4294967295)
    throw Error('Redis 数据库索引无效')
  if (
    form.timeout_ms &&
    (!Number.isInteger(form.timeout_ms) || form.timeout_ms < 100 || form.timeout_ms > 120000)
  )
    throw Error('超时须为 100 到 120000 毫秒')
  if (!redis) return form
  const nodes = redis.nodes.map((s) => s.trim()).filter(Boolean)
  if (!nodes.length || nodes.length > 64) throw Error('请填写 1 到 64 个 Redis 节点')
  if (new Set(nodes).size !== nodes.length) throw Error('Redis 节点重复')
  const endpoints = nodes.map((node) => {
    const parts = /^(\[[a-fA-F0-9:.]+\]|[\p{L}\p{N}_.-]+):(\d+)$/u.exec(node)
    if (!parts || Number(parts[2]) < 1 || Number(parts[2]) > 65535)
      throw Error('每行填写 主机:端口，不含账号、密码或连接串。IPv6 地址请加方括号。')
    return { host: parts[1], port: Number(parts[2]) }
  })
  const master = redis.mode === 'sentinel' ? redis.master.trim() : ''
  if (redis.mode === 'sentinel' && !/^[\w.-]{1,256}$/.test(master))
    throw Error('哨兵主节点名仅支持字母、数字、点、下划线和短横线')
  return {
    ...form,
    ...endpoints[0],
    db_index: redis.mode === 'cluster' ? 0 : form.db_index,
    redis: redis.mode === 'cluster' ? { mode: 'cluster', nodes } : { mode: 'sentinel', nodes, master },
  }
}

export function demoTopology(p: Profile): RedisTopology {
  const nodes: RedisTopology['nodes'] = []
  const deployment = p.redis
  if (deployment?.mode === 'cluster') {
    const seeds = deployment.nodes.slice(0, 3)
    while (seeds.length < 3) seeds.push('cache.demo:' + (7000 + seeds.length))
    seeds.forEach((address, i) => {
      nodes.push({
        address,
        role: 'master',
        primary: null,
        slots: [[Math.ceil((i * 16384) / 3), Math.ceil(((i + 1) * 16384) / 3) - 1]],
      })
      nodes.push({ address: 'replica.demo:' + (7100 + i), role: 'replica', primary: address, slots: [] })
    })
  } else if (deployment?.mode === 'sentinel') {
    nodes.push(
      { address: 'cache.demo:6379', role: 'master', primary: null, slots: [] },
      { address: 'cache.demo:6380', role: 'replica', primary: 'cache.demo:6379', slots: [] },
    )
    for (const address of deployment.nodes)
      nodes.push({ address, role: 'sentinel', primary: null, slots: [] })
  } else nodes.push({ address: p.host + ':' + p.port, role: 'master', primary: null, slots: [] })
  return { nodes, warnings: [] }
}

export function redisSlot(key: string) {
  const first = key.indexOf('{'),
    last = key.indexOf('}', first + 1)
  const tag = first >= 0 && last > first + 1 ? key.slice(first + 1, last) : key
  let crc = 0
  for (const byte of new TextEncoder().encode(tag)) {
    crc ^= byte << 8
    for (let bit = 0; bit < 8; bit++) crc = ((crc << 1) ^ (crc & 0x8000 ? 0x1021 : 0)) & 65535
  }
  return crc % 16384
}
