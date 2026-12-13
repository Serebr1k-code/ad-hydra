import { expect, test } from 'bun:test'
import { objectLink } from './objectLinks'

const BASE = 'http://hydra.test:8080'

test('object_link_roundtrip: builds absolute shareable URLs for traffic and filters', () => {
  // A copied link must open in a new tab; a bare hash only re-navigates this page.
  expect(objectLink('traffic', 'flow-1', BASE)).toBe(`${BASE}/#/traffic/flow-1`)
  expect(objectLink('filters', 'rule-1', BASE)).toBe(`${BASE}/#/filters/rule-1`)
})

test('object_link_roundtrip: reserved characters are encoded on the way in and round-trip via decodeURIComponent', () => {
  for (const id of ['a b', 'a/b', 'a?b', 'a#b', 'a%b', 'é']) {
    const link = objectLink('traffic', id, BASE)
    expect(link.startsWith(`${BASE}/#/traffic/`)).toBe(true)
    const segment = link.slice(`${BASE}/#/traffic/`.length)
    expect(segment).not.toContain(' ')
    expect(decodeURIComponent(segment)).toBe(id)
  }
  expect(objectLink('filters', 'a/b', BASE)).toBe(`${BASE}/#/filters/` + encodeURIComponent('a/b'))
})

test('object_link_roundtrip: unknown kind throws instead of producing a wrong route', () => {
  // @ts-expect-error unknown kind is rejected at runtime too
  expect(() => objectLink('services', 'id', BASE)).toThrow()
  // @ts-expect-error unknown kind is rejected at runtime too
  expect(() => objectLink('', 'id', BASE)).toThrow()
})
