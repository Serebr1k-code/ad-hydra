import { describe, expect, test } from 'bun:test'
import { liveEventsAllowed, type ConsoleMode } from './consoleMode'

describe('live events by mode', () => {
  test('full mode opens the live traffic event stream', () => {
    expect(liveEventsAllowed('full')).toBe(true)
  })
  test('farm mode never opens the live traffic event stream', () => {
    // The route is not served in farm mode; opening it would retry every second.
    expect(liveEventsAllowed('farm')).toBe(false)
  })
})
