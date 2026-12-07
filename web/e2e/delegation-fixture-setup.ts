import { existsSync, lstatSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, unlinkSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { compilerEnvironment } from './compiler-environment.mjs'
import { spawnHennery } from './spawn'

/** Compile once before browser tests, outside per-test/hook deadlines. Keep a
 * separate Cargo home with source caches only, never runner Cargo config. */
export default async function setup() {
  const scratch = mkdtempSync(join(tmpdir(), 'hennery-fixture-compiler-'))
  const cargoHome = resolve('../target/browser-fixture-compiler-home')
  const cache = process.env.CARGO_HOME ?? join(homedir(), '.cargo')
  mkdirSync(cargoHome, { recursive: true })
  for (const part of ['registry', 'git']) {
    if (existsSync(join(cache, part)) && !existsSync(join(cargoHome, part))) {
      const destination = join(cargoHome, part)
      if (lstatSync(destination, { throwIfNoEntry: false })?.isSymbolicLink()) unlinkSync(destination)
      symlinkSync(join(cache, part), destination, 'dir')
    }
  }
  try {
    const build = spawnHennery([resolve('e2e/build-delegation-host.sh')], scratch, {
      ...compilerEnvironment(process.env), CARGO_HOME: cargoHome, CARGO_BUILD_JOBS: '2',
    }, ['ignore', 'ignore', 'inherit'], '/bin/sh')
    const code = await new Promise<number | null>((done, fail) => {
      build.once('error', fail)
      build.once('exit', done)
    })
    if (code !== 0) throw new Error(`Delegation fixture compiler exited with ${code}`)
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}
