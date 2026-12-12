import { describe, expect, test } from 'bun:test'
import { ApiError } from '../src/shared/api/client'
import { parseServiceErrorBody, serviceErrorText, ServiceApiError } from '../src/features/services/serviceApi'

describe('service save error text', () => {
  test('a typed Core error shows the server code and a short message, no JSON', () => {
    const cause = new ServiceApiError('port must be 1..65535', 400, 'invalid_request', 'req-1')
    expect(serviceErrorText(cause)).toBe('Could not save the service (invalid_request): port must be 1..65535')
    expect(serviceErrorText(cause)).not.toContain('{')
  })

  test('a plain ApiError (shared client) still gets a readable prefix', () => {
    expect(serviceErrorText(new ApiError('Record not found', 404))).toBe('Could not save the service: Record not found')
  })

  test('other failures stay human readable', () => {
    expect(serviceErrorText(new Error('Request failed'))).toBe('Request failed')
    expect(serviceErrorText('boom')).toBe('Could not save the service.')
  })
})

describe('Core error body parsing', () => {
  test('the typed {error:{code,message}} envelope is mapped', () => {
    expect(parseServiceErrorBody({ error: { code: 'invalid_request', message: 'port must be 1..65535' } })).toEqual({
      code: 'invalid_request',
      message: 'port must be 1..65535',
    })
  })

  test('a string error and a missing body degrade to something readable', () => {
    expect(parseServiceErrorBody({ error: 'old style' })).toEqual({ code: 'invalid_request', message: 'old style' })
    expect(parseServiceErrorBody(undefined)).toEqual({ code: 'invalid_request', message: 'Request failed (400)' })
    expect(parseServiceErrorBody({ weird: true }, 409)).toEqual({ code: 'invalid_request', message: 'Request failed (409)' })
  })
})
