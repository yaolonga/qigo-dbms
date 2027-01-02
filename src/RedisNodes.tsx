import type { RedisTopology } from './redis'

const labels = { master: '主节点', replica: '从节点', sentinel: '哨兵', standalone: '单机' }
export function RedisNodes({ data }: { data: RedisTopology }) {
  return (
    <div className="redis-nodes" aria-label="Redis 拓扑">
      {data.nodes.map(({ address, role, primary, slots }) => (
        <div className="redis-node" key={[role, address, primary].join('|')}>
          <b data-role={role}>{labels[role]}</b>
          <code>{address}</code>
          <small>
            {primary
              ? '复制自 ' + primary
              : slots.length
                ? '槽位 ' + slots.map(([a, b]) => a + '–' + b).join('、')
                : ''}
          </small>
        </div>
      ))}
      {data.warnings.map((w) => (
        <p className="note" key={w}>
          {w}
        </p>
      ))}
    </div>
  )
}
