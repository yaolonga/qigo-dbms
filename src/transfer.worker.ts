import { runCodec } from './demoCodec'

self.onmessage = async ({ data: { action, input } }) => {
  try {
    const output = await runCodec(action, input)
    self.postMessage({ output }, { transfer: [output] })
  } catch (e) {
    self.postMessage({ error: String(e) })
  }
}
