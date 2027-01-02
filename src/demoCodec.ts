// The demo runs the same db-io registry, sample inference and SQL policy
// as the desktop. Each worker owns a separate WebAssembly instance.
import codec from './transfer.wasm?url'

type Codec = {
  memory: WebAssembly.Memory
  reserve(size: number): number
  transfer(header: number): number
  output(): number
}
let modulePromise: Promise<Codec> | undefined
function load() {
  return (modulePromise ??= fetch(codec).then(async (response) => {
    const { instance } = await WebAssembly.instantiate(await response.arrayBuffer())
    return instance.exports as unknown as Codec
  }))
}
export async function runCodec(action: string, input: ArrayBuffer) {
  const wasm = await load()
  const header = new TextEncoder().encode(action)
  const bytes = new Uint8Array(input)
  const pointer = wasm.reserve(header.length + bytes.length)
  const memory = new Uint8Array(wasm.memory.buffer)
  memory.set(header, pointer)
  memory.set(bytes, pointer + header.length)
  const size = wasm.transfer(header.length)
  const output = new Uint8Array(wasm.memory.buffer, wasm.output(), Math.abs(size)).slice()
  if (size < 0) throw Error(new TextDecoder().decode(output))
  return output.buffer
}

export async function sqlAction(action: string, data: unknown) {
  return new TextDecoder().decode(
    await runCodec(action, new TextEncoder().encode(JSON.stringify(data)).buffer),
  )
}
