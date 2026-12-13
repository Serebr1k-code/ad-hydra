/**
 * Delete one services/filters item against the CURRENT list revision.
 *
 * Deleting with the revision captured when the page loaded fails with a
 * misleading "unknown service"/Bad Request whenever another change is still
 * pending or failed to apply; the honest failure is `revision_conflict`. This
 * helper always re-reads the list first, deletes with that fresh revision, and
 * retries exactly once against a newer revision when Core reports a conflict.
 */
import { ApiError } from '@/shared/api/client'

export interface FreshRevisionDelete {
  id: string
  /** The list read that owns the current snapshot revision. */
  list: () => Promise<{ revision: number }>
  /** The DELETE request for one item at an explicit expected revision. */
  remove: (id: string, expectedRevision: number) => Promise<void>
}

function isRevisionConflict(cause: unknown): boolean {
  return cause instanceof ApiError && (cause.status === 409 || cause.code === 'revision_conflict')
}

export async function deleteWithFreshRevision({ id, list, remove }: FreshRevisionDelete): Promise<void> {
  let revision = (await list()).revision
  try {
    await remove(id, revision)
    return
  } catch (cause) {
    if (!isRevisionConflict(cause)) throw cause
    // One bounded retry against the revision a fresh read reports; if that
    // conflicts too, the error surfaces honestly instead of looping.
    revision = (await list()).revision
    await remove(id, revision)
  }
}
