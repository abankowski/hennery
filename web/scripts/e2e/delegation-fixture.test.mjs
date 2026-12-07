import { test } from 'node:test'
import assert from 'node:assert/strict'
import { compilerEnvironment } from '../../e2e/compiler-environment.mjs'

test('compiler settings reuse CI artifacts without forwarding runner credentials or application configuration', () => {
  assert.deepEqual(compilerEnvironment({
    CARGO_PROFILE_DEV_DEBUG: 'line-tables-only', CARGO_INCREMENTAL: '0',
    RUSTFLAGS: '-C debuginfo=1', NIX_CFLAGS_COMPILE: '-I/store/include',
    CARGO_HOME: '/private/config', CARGO_REGISTRY_TOKEN: 'secret',
    HENNERY_PROFILE: 'trusted', CODEX_HOME: '/private/codex', AWS_SECRET_ACCESS_KEY: 'secret',
  }), {
    CARGO_PROFILE_DEV_DEBUG: 'line-tables-only', CARGO_INCREMENTAL: '0',
    RUSTFLAGS: '-C debuginfo=1', NIX_CFLAGS_COMPILE: '-I/store/include',
  })
})
