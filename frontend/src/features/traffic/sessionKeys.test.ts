import { expect, test } from 'bun:test'
import { elementVisible, isEditableTarget, nextStreamIndex } from './sessionKeys'

function fakeElement(editable = false, rects = 1): HTMLElement {
  return {
    tagName: editable ? 'INPUT' : 'DIV',
    isContentEditable: editable,
    getClientRects: () => rects > 0 ? [{}] : [],
  } as unknown as HTMLElement
}

test('typing targets and editables are never captured by navigation shortcuts', () => {
  expect(isEditableTarget(fakeElement(true))).toBe(true)
  expect(isEditableTarget(fakeElement(false))).toBe(false)
  expect(isEditableTarget(null)).toBe(false)
  expect(isEditableTarget(undefined)).toBe(false)
})

test('a v-show hidden sidebar reports no client rects', () => {
  expect(elementVisible(fakeElement(false, 1))).toBe(true)
  expect(elementVisible(fakeElement(false, 0))).toBe(false)
  expect(elementVisible(null)).toBe(false)
  expect(elementVisible(undefined)).toBe(false)
})

test('stream keys move focus without wrapping past the ends', () => {
  expect(nextStreamIndex('ArrowDown', 5, -1)).toBe(0)
  expect(nextStreamIndex('ArrowDown', 5, 2)).toBe(3)
  expect(nextStreamIndex('ArrowDown', 5, 4)).toBeUndefined()
  expect(nextStreamIndex('ArrowUp', 5, -1)).toBe(4)
  expect(nextStreamIndex('ArrowUp', 5, 2)).toBe(1)
  expect(nextStreamIndex('ArrowUp', 5, 0)).toBeUndefined()
  expect(nextStreamIndex('Home', 5, 3)).toBe(0)
  expect(nextStreamIndex('End', 5, 0)).toBe(4)
  expect(nextStreamIndex('ArrowDown', 0, -1)).toBeUndefined()
})
