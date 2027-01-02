// Regenerate the static demo worker's codec with the locked workspace.
import { execFileSync } from 'node:child_process'
import { copyFileSync } from 'node:fs'

const target = 'wasm32-unknown-unknown'
execFileSync('cargo', ['build', '--locked', '-p', 'db-transfer', '--profile', 'demo', '--target', target], {
  stdio: 'inherit',
})
copyFileSync(
  `${process.env.CARGO_TARGET_DIR || 'target'}/${target}/demo/db_transfer.wasm`,
  'src/transfer.wasm',
)
