/**
 * Debounced preview scheduling with stale-result protection: each schedule
 * bumps a generation, and only a run of the current generation may write
 * results, so an older response can never overwrite a newer one.
 */
export interface PreviewScheduler {
  /** Arms (or re-arms) the debounce; returns the generation it belongs to. */
  schedule(): number
  /** Whether `generation` is still the latest scheduled run. */
  isCurrent(generation: number): boolean
  /** Cancels the pending run and invalidates every outstanding generation. */
  dispose(): void
}

export function createPreviewScheduler(
  run: (generation: number) => Promise<void>,
  delayMs = 250,
): PreviewScheduler {
  let timer: ReturnType<typeof setTimeout> | undefined
  let generation = 0
  return {
    schedule() {
      generation += 1
      const current = generation
      if (timer) clearTimeout(timer)
      timer = setTimeout(() => { void run(current) }, delayMs)
      return current
    },
    isCurrent: candidate => candidate === generation,
    dispose() {
      if (timer) clearTimeout(timer)
      timer = undefined
      generation += 1
    },
  }
}
