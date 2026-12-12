import { expect, test } from 'bun:test'
import { objectLink } from './objectLinks'

test('object_link_roundtrip: builds encoded hash routes for traffic and filters', () => {
  expect(objectLink('traffic', 'flow-1')).toBe('#/traffic/flow-1')
  expect(objectLink('filters', 'rule-1')).toBe('#/filters/rule-1')
})

test('object_link_roundtrip: reserved characters are encoded on the way in and round-trip via decodeURIComponent', () => {
  for (const id of ['a b', 'a/b', 'a?b', 'a#b', 'a%b', 'é']) {
    const link = objectLink('traffic', id)
    expect(link.startsWith('#/traffic/')).toBe(true)
    const segment = link.slice('#/traffic/'.length)
    expect(segment).not.toContain(' ')
    expect(decodeURIComponent(segment)).toBe(id)
  }
  expect(objectLink('filters', 'a/b')).toBe('#/filters/' + encodeURIComponent('a/b'))
})

test('object_link_roundtrip: unknown kind throws instead of producing a wrong route', () => {
  // @ts-expect-error unknown kind is rejected at runtime too
  expect(() => objectLink('services', 'id')).toThrow()
  // @ts-expect-error unknown kind is rejected at runtime too
  expect(() => objectLink('', 'id')).toThrow()
})
