import { describe, expect, test } from 'bun:test'
import { ApiError, errorMessage } from './client'
import { ERROR_HINTS, errorHint, errorText, parseErrorBody } from './errors'

describe('parseErrorBody', () => {
  test('the typed {error:{code,message}} envelope keeps both parts', () => {
    expect(parseErrorBody({ error: { code: 'invalid_request', message: 'port must be 1..65535' } }, 400)).toEqual({
      code: 'invalid_request',
      message: 'port must be 1..65535',
    })
  })

  test('a bare {error:"<code>"} body keeps the literal code', () => {
    expect(parseErrorBody({ error: 'not_found' }, 404)).toEqual({
      code: 'not_found',
      message: 'Request failed (404)',
    })
  })

  test('a missing or malformed body degrades to the status line without a code', () => {
    expect(parseErrorBody(undefined, 503)).toEqual({ message: 'Request failed (503)' })
    expect(parseErrorBody({ unrelated: true }, 409)).toEqual({ message: 'Request failed (409)' })
    expect(parseErrorBody('nope', 500)).toEqual({ message: 'Request failed (500)' })
  })

  test('the request id survives the parse', () => {
    expect(parseErrorBody({ error: { code: 'c', message: 'm' }, request_id: 'req-9' }, 400).requestId).toBe('req-9')
  })
})

describe('errorHint', () => {
  test('known codes have a sentence and unknown codes have none', () => {
    expect(errorHint('quota_exhausted')).toBe('A storage or count limit was reached. Remove old items first.')
    expect(errorHint('totally_made_up')).toBeUndefined()
    expect(Object.keys(ERROR_HINTS).length).toBeGreaterThan(10)
    for (const sentence of Object.values(ERROR_HINTS)) {
      expect(sentence).not.toMatch(/[{}<>]|at .*\.rs|SQL/i)
    }
  })
})

describe('errorText', () => {
  test('a server code is shown literally with its hint sentence', () => {
    const cause = new ApiError('port must be 1..65535', 400, 'invalid_request', 'req-1')
    expect(errorText(cause, 'save the service')).toBe(
      'Could not save the service (invalid_request). port must be 1..65535',
    )
  })

  test('a server code beats the status fallback', () => {
    const cause = new ApiError('', 404, 'quota_exhausted')
    expect(errorText(cause, 'queue the run', { preferHint: true })).toBe(
      'Could not queue the run (quota_exhausted). A storage or count limit was reached. Remove old items first.',
    )
  })

  test('a known code without a server message uses its hint', () => {
    const cause = new ApiError('Request failed (503)', 503, 'unavailable')
    expect(errorText(cause, 'load the farm')).toBe(
      'Could not load the farm (unavailable). Hydra is temporarily unavailable. Try again shortly.',
    )
  })

  test('an unknown code still shows the code with a generic sentence', () => {
    const cause = new ApiError('weird internal state', 500, 'warp_core_fault')
    const text = errorText(cause, 'save the exploit', { preferHint: true })
    expect(text).toBe(
      'Could not save the exploit (warp_core_fault). Hydra reported a problem it could not describe. Try again or reload the page.',
    )
    expect(text).not.toContain('weird internal state')
  })

  test('without a code the HTTP status decides', () => {
    expect(errorText(new ApiError('x', 409), 'save the target', { preferHint: true })).toBe(
      'Could not save the target (conflict). Someone changed this item in the meantime. Reload the page and try again.',
    )
    expect(errorText(new ApiError('x', 429), 'queue the run', { preferHint: true })).toContain('(rate_limited)')
    expect(errorText(new ApiError('x', 503), 'load the farm', { preferHint: true })).toContain('(unavailable)')
    expect(errorText(new ApiError('x', 400), 'save the exploit', { preferHint: true })).toContain('(invalid_request)')
    expect(errorText(new ApiError('x', 500), 'save the exploit', { preferHint: true })).toContain('(request_failed)')
  })

  test('without a code an ambiguous status falls back to the old message patterns', () => {
    expect(errorText(new ApiError('run history quota exhausted', 400), 'queue the run', { preferHint: true })).toBe(
      'Could not queue the run (quota_exhausted). A storage or count limit was reached. Remove old items first.',
    )
    expect(errorText(new ApiError('idempotency conflict', 400), 'queue the run', { preferHint: true })).toContain('(conflict)')
    expect(errorText(new ApiError('version not uploaded', 400), 'save the exploit', { preferHint: true })).toContain('(not_found)')
  })

  test('the reference id and never raw JSON reach the operator', () => {
    const cause = new ApiError('{"error":"boom"}', 500, 'boom')
    const text = errorText(cause, 'save the service')
    expect(text).toContain('(boom)')
    expect(text).not.toContain('{')
  })

  test('local validation messages pass through unchanged', () => {
    expect(errorText(new Error('Enter an exploit name.'), 'save the exploit')).toBe('Enter an exploit name.')
    expect(errorText('Choose a file or paste the exploit code.', 'save the exploit')).toBe(
      'Choose a file or paste the exploit code.',
    )
    expect(errorText(undefined, 'save the exploit')).toBe(
      'Could not save the exploit (request_failed). Hydra reported a problem it could not describe. Try again or reload the page.',
    )
  })

  test('errorMessage (the generic fallback) always carries the literal code', () => {
    expect(errorMessage(new ApiError('port must be 1..65535', 400, 'invalid_request'))).toBe(
      'port must be 1..65535 (invalid_request)',
    )
    expect(errorMessage(new ApiError('Request failed (404)', 404, 'not_found'))).toBe(
      'This item no longer exists. Reload the page. (not_found)',
    )
    expect(errorMessage(new ApiError('x', 500, 'brand_new_code'))).toBe(
      'Hydra reported a problem it could not describe. Try again or reload the page. (brand_new_code)',
    )
    expect(errorMessage(new ApiError('x', 500))).toContain('(request_failed)')
    expect(errorMessage(new ApiError('m', 409, 'conflict', 'req-3'))).toContain('Reference: req-3')
    expect(errorMessage(new Error('offline'))).toBe('offline')
    expect(errorMessage(undefined)).toBe('Request failed')
  })
})
