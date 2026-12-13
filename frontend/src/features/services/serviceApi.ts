/**
 * Service save requests through the shared API client.
 *
 * The shared client keeps the HTTP status and the literal server error code
 * (`invalid_request`, `revision_conflict`, …), so the readable sentence and the
 * code come from the one shared mapping in `@/shared/api/errors`. The server
 * message of a typed Core error envelope (`{error:{code,message}}`) is
 * operator-facing validation text and is shown after the code.
 */

import { api } from '@/shared/api/client'
import { errorText } from '@/shared/api/errors'

/** Same request flow as every other call; the shared client carries the code. */
export async function serviceRequest<T = Record<string, unknown>>(
  path: string,
  method = 'GET',
  value?: unknown,
): Promise<T> {
  return api<T>(path, method, value)
}

/** Short, human-readable save failure with the server's code when known. */
export function serviceErrorText(cause: unknown, action = 'save the service'): string {
  return errorText(cause, action)
}
