/**
 * Service save requests with typed Core error envelopes.
 *
 * The shared API client keeps only the human message of an error response, so
 * the server's error code (`invalid_request`, `revision_conflict`, …) would be
 * lost. The form shows both, e.g. "Could not save the service
 * (invalid_request): port must be 1–65535", so this wrapper mirrors the
 * shared client's request flow (same base URL, bearer token, one silent
 * 401 refresh) while keeping the typed envelope.
 */

import { apiBaseUrl } from '@/shared/config/env'
import { accessToken, accessTokenFresh, ApiError, refresh } from '@/shared/api/client'

export class ServiceApiError extends Error {
  constructor(
    message: string,
    public status: number,
    public code: string,
    public requestId?: string,
  ) {
    super(message)
  }
}

/** Map a Core error body (`{error:{code,message}}`) to its readable parts. */
export function parseServiceErrorBody(body: unknown, status = 400): { code: string; message: string } {
  if (body && typeof body === 'object' && 'error' in body) {
    const error = (body as { error: unknown }).error
    if (error && typeof error === 'object' && 'message' in error && typeof error.message === 'string') {
      const code = 'code' in error && typeof error.code === 'string' ? error.code : 'invalid_request'
      return { code, message: error.message }
    }
    if (typeof error === 'string' && error) return { code: 'invalid_request', message: error }
  }
  return { code: 'invalid_request', message: `Request failed (${status})` }
}

/**
 * Send a service request like the shared client, but throw `ServiceApiError`
 * with the server's error code. One silent 401 refresh, exactly like `api()`.
 */
export async function serviceRequest<T = Record<string, unknown>>(
  path: string,
  method = 'GET',
  value?: unknown,
): Promise<T> {
  const send = () => {
    const headers: Record<string, string> = { Authorization: `Bearer ${accessToken()}` }
    if (value !== undefined) headers['Content-Type'] = 'application/json'
    return fetch(`${apiBaseUrl}/v1${path}`, {
      method,
      credentials: 'same-origin',
      headers,
      body: value === undefined ? undefined : JSON.stringify(value),
    })
  }
  if (!accessToken() || !accessTokenFresh()) await refresh()
  let response = await send()
  if (response.status === 401) {
    await refresh()
    response = await send()
  }
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => undefined)
    const parsed = parseServiceErrorBody(body, response.status)
    throw new ServiceApiError(parsed.message, response.status, parsed.code, response.headers.get('x-request-id') || undefined)
  }
  return response.status === 204 ? (undefined as T) : ((await response.json()) as T)
}

/** Short, human-readable save failure with the server's code when known. */
export function serviceErrorText(cause: unknown, action = 'save the service'): string {
  if (cause instanceof ServiceApiError) return `Could not ${action} (${cause.code}): ${cause.message}`
  if (cause instanceof ApiError) return `Could not ${action}: ${cause.message}`
  if (cause instanceof Error) return cause.message
  return `Could not ${action}.`
}
