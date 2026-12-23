import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, test } from 'vitest'

/** Every stylesheet of the client ships in one bundle, so two that place
 *  the switch's knob add up: `left` from one and `transform` from the other
 *  put it past the track's end. */
test('one stylesheet alone draws the switch', () => {
  const src = join(process.cwd(), 'src')
  const drawn = readdirSync(src, { recursive: true, encoding: 'utf8' })
    .filter(file => file.endsWith('.css'))
    .filter(file => /\.plain-switch(:checked)?::after/.test(readFileSync(join(src, file), 'utf8')))
  expect(drawn).toEqual([join('components', 'ui', 'ui.css')])
})
