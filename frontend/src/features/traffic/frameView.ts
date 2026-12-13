/**
 * Operator-facing view of the framing decoder's messages (TODO §5).
 *
 * Guard's delimiter / fixed_size / length_prefix decoders emit bounded fields:
 * `frame.bytes`, `frame.count`, `frame.pending_bytes` and, on a rejected
 * frame, `frame.error` plus `frame.declared`. This module turns them into
 * short facts and one plain sentence — never a raw field dump or byte-array
 * JSON — while the captured bytes stay the primary record.
 */

import { record, text, type Message } from './traffic'

const FRAME_FIELD = 'frame.'

export function isFramedMessage(message: Pick<Message, 'fields' | 'message_type'>): boolean {
  return message.message_type === 'frame' || message.message_type === 'frame_error' ||
    Object.keys(message.fields).some(key => key.startsWith(FRAME_FIELD))
}

function fieldNumber(fields: Message['fields'], key: string): number | undefined {
  const value = record(fields[key]).value
  if (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0) return value
  if (typeof value === 'string' && /^[0-9]+$/.test(value)) return Number(value)
  return undefined
}

function fieldBool(fields: Message['fields'], key: string): boolean {
  return record(fields[key]).value === true
}

function bytesTotal(fields: Message['fields']): number | undefined {
  const field = record(fields['frame.bytes'])
  if (field.type !== 'list' || !Array.isArray(field.value)) return undefined
  let total = 0
  for (const item of field.value) {
    const value = record(item).value
    if (!Array.isArray(value)) return undefined
    total += value.length
  }
  return total
}

/**
 * One plain sentence for a rejected frame. Guard refuses an impossible
 * declared length (the field quotes what the sender declared) or an
 * over-long buffered stream, and pauses framing until the stream resets.
 */
export function frameErrorText(fields: Message['fields']): string | undefined {
  if (!fieldBool(fields, 'frame.error')) return undefined
  const declared = fieldNumber(fields, 'frame.declared')
  const reason = declared === undefined
    ? 'the buffered stream exceeded the maximum frame length'
    : `declared length too large (${declared} bytes)`
  return `Frame rejected: ${reason}. Framing pauses until the stream resets.`
}

export interface FrameView {
  /** Present only when Guard reported `frame.error`. */
  error?: string
  /** Short facts joined with `·` by the view, never raw JSON. */
  facts: string[]
}

export function frameView(message: Pick<Message, 'fields' | 'message_type'>): FrameView | undefined {
  if (!isFramedMessage(message)) return undefined
  const facts: string[] = []
  const fields = message.message_type === 'frame_error' && !fieldBool(message.fields, 'frame.error')
    ? { ...message.fields, 'frame.error': { type: 'bool', value: true } }
    : message.fields
  const error = frameErrorText(fields)
  const count = fieldNumber(message.fields, 'frame.count')
  const total = bytesTotal(message.fields)
  const pending = fieldNumber(message.fields, 'frame.pending_bytes')
  if (count !== undefined) facts.push(`${count} ${count === 1 ? 'frame' : 'frames'} decoded`)
  if (total !== undefined) facts.push(`${total} ${total === 1 ? 'byte' : 'bytes'} of frames`)
  if (pending !== undefined && pending > 0) facts.push(`${pending} bytes buffered for the next frame`)
  return error === undefined && facts.length === 0 ? undefined : { error, facts }
}

/** One-line summary used where the raw field dump would show byte arrays. */
export function frameSummaryText(message: Pick<Message, 'fields'>): string {
  const view = frameView({ ...message, message_type: 'frame' })
  if (view?.error) return view.error
  return view?.facts.join(' · ') || text(record(message.fields['frame.count']).value) || 'Framed stream data.'
}
