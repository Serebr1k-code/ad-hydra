import { describe, expect, test } from 'bun:test'
import { ApiError } from '@/shared/api/client'
import { friendlyError } from './errors'

describe('friendlyError', () => {
  test('maps server status codes to one plain sentence ending with the code', () => {
    expect(friendlyError(new ApiError('revision conflict', 409), 'save the exploit')).toBe(
      'Could not save the exploit (conflict). Someone changed this item in the meantime. Reload the page and try again.',
    )
    expect(friendlyError(new ApiError('upload size invalid', 400), 'save the exploit')).toBe(
      'Could not save the exploit (invalid_request). Check the fields and try again.',
    )
    expect(friendlyError(new ApiError('missing resource', 404), 'load the run')).toBe(
      'Could not load the run (not_found). This item no longer exists. Reload the page.',
    )
    expect(friendlyError(new ApiError('too many requests', 429), 'queue the run')).toBe(
      'Could not queue the run (rate_limited). Too many requests at once. Wait a moment and try again.',
    )
    expect(friendlyError(new ApiError('core is restarting', 503), 'load the farm')).toBe(
      'Could not load the farm (unavailable). Hydra is temporarily unavailable. Try again shortly.',
    )
  })

  test('server message wording refines the status-derived code', () => {
    expect(friendlyError(new ApiError('run history quota exhausted', 400), 'queue the run')).toBe(
      'Could not queue the run (quota_exhausted). A storage or count limit was reached. Remove old items first.',
    )
    expect(friendlyError(new ApiError('idempotency conflict', 400), 'queue the run')).toBe(
      'Could not queue the run (conflict). Someone changed this item in the meantime. Reload the page and try again.',
    )
    expect(friendlyError(new ApiError('version not uploaded', 400), 'save the exploit')).toBe(
      'Could not save the exploit (not_found). This item no longer exists. Reload the page.',
    )
  })

  test('unknown server errors fall back to a generic sentence plus the code', () => {
    expect(friendlyError(new ApiError('weird internal state', 500), 'save the exploit')).toBe(
      'Could not save the exploit (request_failed). Hydra reported a problem it could not describe. Try again or reload the page.',
    )
    expect(friendlyError(new ApiError('', 418), 'load the farm')).toBe(
      'Could not load the farm (request_failed). Hydra reported a problem it could not describe. Try again or reload the page.',
    )
  })

  test('local validation messages pass through unchanged', () => {
    expect(friendlyError(new Error('Enter an exploit name.'), 'save the exploit')).toBe('Enter an exploit name.')
    expect(friendlyError('Choose a file or paste the exploit code.', 'save the exploit')).toBe(
      'Choose a file or paste the exploit code.',
    )
    expect(friendlyError(undefined, 'save the exploit')).toBe('Could not save the exploit (request_failed). Hydra reported a problem it could not describe. Try again or reload the page.')
  })
})
