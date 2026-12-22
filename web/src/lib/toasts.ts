// Short notices at the bottom of the shell (redesign 2026-12 §5,
// `GoneToast`): "<title> was deleted." and the like. One store for the
// page; a toast goes after a while, or when its × is pressed.
import { useSyncExternalStore } from 'react'

export interface Toast {
  id: number
  text: string
  /** An optional link beside the text ("What is left"). */
  link?: { to: string; label: string }
}

/** How long a toast stays, in milliseconds, unless dismissed. */
export const TOAST_MS = 8000

let toasts: readonly Toast[] = []
let next = 1
const listeners = new Set<() => void>()
const timers = new Map<number, ReturnType<typeof setTimeout>>()

function emit() { for (const listener of listeners) listener() }

export function showToast(text: string, link?: Toast['link'], ms = TOAST_MS): number {
  const id = next++
  toasts = [...toasts, { id, text, link }]
  if (ms > 0) timers.set(id, setTimeout(() => dismissToast(id), ms))
  emit()
  return id
}

export function dismissToast(id: number): void {
  const timer = timers.get(id)
  if (timer) { clearTimeout(timer); timers.delete(id) }
  if (!toasts.some(toast => toast.id === id)) return
  toasts = toasts.filter(toast => toast.id !== id)
  emit()
}

/** Tests: forget every toast. */
export function clearToasts(): void {
  for (const timer of timers.values()) clearTimeout(timer)
  timers.clear()
  toasts = []
  emit()
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

export function useToasts(): readonly Toast[] {
  return useSyncExternalStore(subscribe, () => toasts, () => toasts)
}
