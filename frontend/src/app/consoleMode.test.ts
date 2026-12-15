import { describe, expect, test } from 'bun:test'
import { CONSOLE_SECTIONS, parseConsoleMode, redirectFor, visibleSections } from './consoleMode'

describe('console mode', () => {
  test('full mode shows every section', () => {
    expect(visibleSections('full').map(s => s.path)).toEqual(CONSOLE_SECTIONS.map(s => s.path))
  })

  test('farm mode shows Farm, Flags and Settings only', () => {
    expect(visibleSections('farm').map(s => s.path)).toEqual(['/farm', '/flags', '/settings'])
  })

  test('farm mode redirects a full-only page to Farm', () => {
    expect(redirectFor('farm', '/traffic/abc')).toBe('/farm')
    expect(redirectFor('farm', '/filters?service=x')).toBe('/farm')
    expect(redirectFor('farm', '/services')).toBe('/farm')
    expect(redirectFor('farm', '/mirroring')).toBe('/farm')
  })

  test('farm mode leaves its own pages and the root alone', () => {
    for (const path of ['/farm', '/flags', '/settings', '/']) {
      expect(redirectFor('farm', path)).toBeUndefined()
    }
  })

  test('full mode never redirects', () => {
    expect(redirectFor('full', '/traffic/abc')).toBeUndefined()
    expect(redirectFor('full', '/services')).toBeUndefined()
  })

  test('an unknown or missing mode value is treated as full', () => {
    expect(parseConsoleMode({ mode: 'nope' })).toBe('full')
    expect(parseConsoleMode(undefined)).toBe('full')
    expect(parseConsoleMode(null)).toBe('full')
  })

  test('the mode value is read from the endpoint body', () => {
    expect(parseConsoleMode({ mode: 'farm' })).toBe('farm')
    expect(parseConsoleMode({ mode: 'full' })).toBe('full')
  })
})
