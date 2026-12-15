/**
 * Which console sections a Core process serves. Core reports its start-up mode
 * through `GET /api/v1/system/mode`; `farm` starts without traffic, filters,
 * mirroring or Guard, so those sections are hidden and their routes redirect.
 */

export type ConsoleMode = 'full' | 'farm'

export interface Section {
  name: string
  path: string
}

export const CONSOLE_SECTIONS: readonly Section[] = [
  { name: 'Services', path: '/services' },
  { name: 'Filters', path: '/filters' },
  { name: 'Traffic', path: '/traffic' },
  { name: 'Mirroring', path: '/mirroring' },
  { name: 'Farm', path: '/farm' },
  { name: 'Flags', path: '/flags' },
  { name: 'Users / audit', path: '/users' },
  { name: 'Settings', path: '/settings' },
]

const FARM_MODE_PATHS: readonly string[] = ['/farm', '/flags', '/settings']

export function visibleSections(mode: ConsoleMode): readonly Section[] {
  if (mode === 'full') return CONSOLE_SECTIONS
  return CONSOLE_SECTIONS.filter(section => FARM_MODE_PATHS.includes(section.path))
}

/** A page this mode does not serve is sent to Farm; otherwise `undefined`. */
export function redirectFor(mode: ConsoleMode, path: string): string | undefined {
  if (mode === 'full') return undefined
  const clean = path.split(/[?#]/)[0]!.replace(/\/+$/, '') || '/'
  if (clean === '/' || FARM_MODE_PATHS.includes(clean)) return undefined
  return '/farm'
}

/** The mode value from `/system/mode`; anything unknown is treated as full. */
export function parseConsoleMode(value: unknown): ConsoleMode {
  const mode = (value as { mode?: unknown } | null | undefined)?.mode
  return mode === 'farm' ? 'farm' : 'full'
}

export const FARM_MODE_HEADER = 'Farm-only mode'

/** The live event stream is a traffic route; farm mode does not serve it. */
export function liveEventsAllowed(mode: ConsoleMode): boolean {
  return mode === 'full'
}
