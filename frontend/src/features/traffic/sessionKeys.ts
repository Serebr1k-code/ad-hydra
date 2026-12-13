/**
 * Sidebar stream-key navigation helpers (Ctrl+Arrow/Home/End), kept pure so
 * keyboard boundaries are unit tested without a DOM component harness.
 */

/** Typing targets must never be captured by list navigation shortcuts. */
export function isEditableTarget(target: EventTarget | null | undefined): boolean {
  if (target === null || target === undefined || typeof target !== 'object') return false
  const tag = (target as { tagName?: unknown }).tagName
  if (typeof tag === 'string' && (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT')) return true
  return (target as { isContentEditable?: unknown }).isContentEditable === true
}

/** `v-show` hides via display:none; getClientRects() then reports no boxes. */
export function elementVisible(el: HTMLElement | undefined | null): boolean {
  if (!el) return false
  return el.getClientRects().length > 0
}

export type StreamKey = 'ArrowUp' | 'ArrowDown' | 'Home' | 'End'

/**
 * Next focused card index for Ctrl+Arrow/Home/End; undefined when the key must
 * not move focus (list empty, or an Arrow key already at the edge — no wrap).
 * `currentIndex` of -1 (or anything invalid) means nothing is focused yet, so
 * ArrowDown starts at the top and ArrowUp at the bottom.
 */
export function nextStreamIndex(key: StreamKey, count: number, currentIndex: number): number | undefined {
  const last = count - 1
  if (count <= 0) return undefined
  const at = Number.isInteger(currentIndex) && currentIndex >= 0 ? Math.min(currentIndex, last) : -1
  switch (key) {
    case 'Home': return 0
    case 'End': return last
    case 'ArrowDown': return at === last ? undefined : at === -1 ? 0 : at + 1
    case 'ArrowUp': return at === -1 ? last : at === 0 ? undefined : at - 1
  }
}
