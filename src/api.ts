import { demoTopology, type RedisTopology } from './redis'
import { invoke, isTauri } from '@tauri-apps/api/core'
import {
  sampleProfiles,
  type Profile,
  type Target,
  type Request,
  type Reply,
  type MongoOperation,
  type MongoReply,
} from './model'

export const demo = !isTauri()
const storageKey = 'qigo.demo.profiles.v1'
export async function profiles(): Promise<Profile[]> {
  if (!demo) return invoke('list_profiles')
  const stored = localStorage.getItem(storageKey)
  return stored ? JSON.parse(stored) : sampleProfiles
}

export async function save(profile: Profile, password?: string) {
  if (!demo) return invoke('save_profile', { profile, password: password ?? null })
  const next = [...(await profiles())]
  const i = next.findIndex((p) => p.id === profile.id)
  next[i < 0 ? next.length : i] = profile
  localStorage.setItem(storageKey, JSON.stringify(next))
}

export async function remove(id: string) {
  if (!demo) return invoke('delete_profile', { id })
  localStorage.setItem(storageKey, JSON.stringify((await profiles()).filter((p) => p.id !== id)))
  worker?.postMessage({ remove: id })
}

export async function testConnection(profile: Profile, password?: string): Promise<RedisTopology | null> {
  if (demo) return profile.driver === 'redis' ? demoTopology(profile) : null
  return invoke('test_connection', { profile, password: password ?? null })
}

// A worker keeps long-running demonstration SQL off the UI thread.
let worker: Worker | undefined
let sequence = 0
const pending = new Map<number, { resolve: (v: unknown) => void; reject: (err: string) => void }>()
function browserRequest(profile: Profile, database: string, request: Request) {
  if (!worker) {
    worker = new Worker(new URL('./demo.worker.ts', import.meta.url), { type: 'module' })
    worker.onmessage = ({ data: { seq, value, error } }) => {
      const call = pending.get(seq)
      pending.delete(seq)
      if (error) call?.reject(error)
      else call?.resolve(value)
    }
    worker.onerror = () => {
      pending.forEach((p) => p.reject('演示数据库加载失败，请刷新后重试'))
      pending.clear()
      worker?.terminate()
      worker = undefined
    }
  }
  const seq = ++sequence
  return new Promise<unknown>((resolve, reject) => {
    pending.set(seq, { resolve, reject })
    worker!.postMessage({ seq, profile, database, request })
  })
}

export async function request<R extends Request>(target: Target, request: R): Promise<Reply[R['kind']]> {
  if (!demo) return invoke('request_db', { id: target.id, database: target.database, request })
  const profile = (await profiles()).find((p) => p.id === target.id)
  if (!profile) throw Error('请先选择一个连接')
  return browserRequest(profile, target.database, request) as Promise<Reply[R['kind']]>
}

export function mongoRequest<O extends MongoOperation>(target: Target, operation: O) {
  return request(target, { kind: 'mongo', database: target.database, operation }) as Promise<
    MongoReply[O['action']]
  >
}
