import '@testing-library/jest-dom/vitest'
import { configure } from '@testing-library/react'

// jsdom 31.1 adds matchMedia with a real default viewport. These layout-free
// tests opt into media queries with explicit stubs; retain the no-matchMedia
// fallback unless a test supplies one, rather than assuming a desktop width.
if (typeof window !== 'undefined') {
  Object.defineProperty(window, 'matchMedia', { configurable: true, writable: true, value: undefined })
}

// `findBy*` and `waitFor` give up after 1 s by default: on a loaded machine
// a whole app's first render can take longer. Kept well below the test
// timeout (vite.config.ts), so a wait that never ends fails with its own
// message, not as a timed-out test.
configure({ asyncUtilTimeout: 5000 })
