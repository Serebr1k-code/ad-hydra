import { describe, expect, test } from 'bun:test'
import { ApiError } from '../src/shared/api/client'
import { serviceErrorText } from '../src/features/services/serviceApi'

describe('service save error text', () => {
  test('a typed Core error shows the server code and a short message, no JSON', () => {
    const cause = new ApiError('port must be 1..65535', 400, 'invalid_request', 'req-1')
    expect(serviceErrorText(cause)).toBe('Could not save the service (invalid_request). port must be 1..65535')
    expect(serviceErrorText(cause)).not.toContain('{')
  })

  test('a revision conflict keeps the server code readable', () => {
    expect(serviceErrorText(new ApiError('revision moved', 409, 'revision_conflict'))).toBe(
      'Could not save the service (revision_conflict). Someone changed this item in the meantime. Reload the page and try again.',
    )
  })

  test('a code-less ApiError (older Core) still gets a readable prefix', () => {
    expect(serviceErrorText(new ApiError('Record not found', 404))).toBe(
      'Could not save the service (not_found). This item no longer exists. Reload the page.',
    )
  })

  test('other failures stay human readable', () => {
    expect(serviceErrorText(new Error('Request failed'))).toBe('Request failed')
    expect(serviceErrorText('boom')).toBe('boom')
    expect(serviceErrorText(undefined)).toBe(
      'Could not save the service (request_failed). Hydra reported a problem it could not describe. Try again or reload the page.',
    )
  })
})
