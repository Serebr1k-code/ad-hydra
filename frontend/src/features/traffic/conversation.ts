import { initialStreamMode, record, streamText, type Message } from './traffic'
import { captureView } from './capture'
import { segments, type FlagSpan, type HighlightSegment } from './highlight'
import { compileFlagPattern, flagSegments } from './flagPattern'
import type { SearchItem } from './liveSocket'

export type StreamMode = 'decoded' | 'terminal'

/** Older Guard versions published rolling inspection copies as messages.
 * Preserve a selected legacy search result without repeating every window. */
export function conversationRows(rows: Message[], focusedId?: string): Message[] {
  return rows.filter(row => row.reason !== 'stream_window' || row.message_id === focusedId)
}

/** Raw services render the decoded/raw conversation; the old 'bytes' mode drew nothing. */
export function streamMode(protocolId: string): StreamMode {
  return initialStreamMode(protocolId) === 'terminal' ? 'terminal' : 'decoded'
}

/** Client-perspective direction labels for one captured message. */
export function sentLabel(direction: unknown): string {
  return direction === 1 ? 'Sent' : direction === 2 ? 'Received' : 'Unknown direction'
}

/** Clock time with milliseconds; a stable UTC rendering for conversation rows. */
export function timeLabel(ms: unknown): string {
  return typeof ms === 'number' && Number.isFinite(ms) ? new Date(ms).toISOString().slice(11, 23) : 'unknown time'
}

/** Signed gap to the previous visible message; absent when either time is unknown. */
export function deltaLabel(currentMs: unknown, previousMs: unknown): string | undefined {
  if (typeof currentMs !== 'number' || !Number.isFinite(currentMs)) return undefined
  if (typeof previousMs !== 'number' || !Number.isFinite(previousMs)) return undefined
  const seconds = (currentMs - previousMs) / 1000
  return `${seconds >= 0 ? '+' : ''}${seconds.toFixed(3)} s`
}

/** Last known payload size: `original_size` first, then the observed `wire_bytes`. */
export function sizeLabel(message: Pick<Message, 'original_size' | 'wire_bytes'>): string | undefined {
  const size = typeof message.original_size === 'number' && Number.isFinite(message.original_size) && message.original_size > 0
    ? message.original_size
    : typeof message.wire_bytes === 'number' && Number.isFinite(message.wire_bytes) && message.wire_bytes > 0
      ? message.wire_bytes
      : undefined
  return size === undefined ? undefined : `${size} B`
}

export interface MessageMeta { direction: string; time: string; delta?: string; size?: string }

/** The readable one-line header shown above each conversation row. */
export function messageMeta(message: Message, previous: Message | undefined): MessageMeta {
  return {
    direction: sentLabel(message.direction),
    time: timeLabel(message.occurred_ms),
    delta: deltaLabel(message.occurred_ms, previous?.occurred_ms),
    size: sizeLabel(message),
  }
}

/** Core's display_text may contain only decoder labels, or multiple copies of the text. */
export function payloadText(message: Message): string | undefined {
  const field = record(message.fields['utf8.text'])
  if (field.type === 'string' && typeof field.value === 'string') return field.value
  if (message.preview) return message.preview
  const labels = [message.protocol_id, message.message_type].filter(Boolean).join('\n')
  if (message.display_text && message.display_text !== labels) return message.display_text
}

export function bodyText(message: Message): string {
  const text = payloadText(message)
  if (text !== undefined) return text
  if (Object.keys(message.fields ?? {}).length > 0) return streamText(message)
  return rawFallbackText(message)
}

/**
 * Short readable sentence instead of a wall of diagnostics when nothing was
 * decoded for a message; the capture preview stands in when Core supplied one.
 */
export function rawFallbackText(message: Message): string {
  const view = captureView(message)
  if (typeof view.previewText === 'string' && view.previewText.trim() !== '') {
    return view.previewTruncated ? `${view.previewText}\n[preview truncated]` : view.previewText
  }
  const bytes = view.wireBytes ?? view.prefixLen
  if (view.showBytes && bytes !== undefined && bytes > 0) return `(No decoded content. ${bytes} bytes were captured; use "Show bytes" below to read the raw payload.)`
  if (view.showBytes) return '(No decoded content yet; the captured bytes may appear as parsing progresses.)'
  return '(No decoded content was retained for this message.)'
}

/** Flag highlighting: validated server spans first, else the safe client pattern preview. */
export function bodySegments(text: string, spans: readonly FlagSpan[] | null | undefined, pattern?: string | null): HighlightSegment[] {
  if (spans && spans.length) return segments(text, spans)
  return flagPreviewSegments(text, pattern)
}

/** Client-side flag preview with the linear-safe pattern subset only. */
export function flagPreviewSegments(text: string, pattern?: string | null): HighlightSegment[] {
  return flagSegments(text, compileFlagPattern(pattern))
}

/** Search-hit snippet segments; only validated server spans are highlighted. */
export function hitSegments(hit: SearchItem | undefined | null): HighlightSegment[] {
  if (!hit || typeof hit.snippet !== 'string') return []
  return segments(hit.snippet, [...(hit.spans ?? []), ...(hit.flag_spans ?? [])])
}

/** Live follow applies only when the reader is already near the bottom. */
export function nearBottom(el: HTMLElement | undefined, tolerance = 96): boolean {
  if (!el) return true
  return el.scrollHeight - el.scrollTop - el.clientHeight <= tolerance
}

export type PageAnchor = 'focused' | 'top' | 'bottom'
export type HistoryMoveDirection = 'older' | 'newer' | 'first' | 'latest'

/** Where a replaced conversation page should scroll to. */
export function pageAnchor(move: HistoryMoveDirection | undefined, focused: boolean): PageAnchor {
  if (focused) return 'focused'
  if (move === 'older' || move === 'first') return 'top'
  return 'bottom'
}
