import type { PreviewResponse, StreamResult as StreamPreviewResult } from '@/generated/contracts'
export type { StreamPreviewResult }

type Call = (path: string, method?: string, value?: unknown) => Promise<unknown>

/** Draft preview body: the rule payload wrapped with a neutral revision. */
export function draftPreviewRequest(filter: Record<string, unknown>, flowIds: string[]): Record<string, unknown> {
  return { filter: { ...filter, expected_revision: 0 }, flow_ids: flowIds }
}

/** Preview an unsaved draft against captured streams. */
export async function previewDraft(call: Call, filter: Record<string, unknown>, flowIds: string[]): Promise<PreviewResponse> {
  return await call('/filters/preview', 'POST', draftPreviewRequest(filter, flowIds)) as PreviewResponse
}

/** Preview a saved rule against one stored stream. */
export async function previewSaved(call: Call, filterId: string, flowId: string): Promise<PreviewResponse> {
  return await call('/filters/preview', 'POST', { filter_id: filterId, flow_ids: [flowId] }) as PreviewResponse
}

/**
 * Plain-terms verdict for one preview result. Unavailable captures are stated
 * as such; a partial capture never claims a definitive "would pass".
 */
export function previewVerdict(
  result: Pick<StreamPreviewResult, 'state' | 'matched' | 'would_block'>,
  mode = 'enforce',
): string {
  const partial = result.state === 'partial' ? ' · partial capture' : ''
  if (result.state === 'not_retained') return 'Stream not testable: its bytes are no longer stored.'
  if (result.state === 'decoder_error') return 'Stream not testable: the stored stream could not be replayed.'
  if (result.state === 'active') return 'Stream still open. Test again after it closes.'
  if (result.would_block) return 'Would block' + partial
  if (result.matched) return (mode === 'shadow' ? 'Matches · observe only' : 'Matches · non-blocking action') + partial
  return result.state === 'partial' ? 'Inconclusive · some data could not be checked' : 'No match · would pass'
}
