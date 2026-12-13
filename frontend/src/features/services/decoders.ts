/**
 * Capture decoder choices for the service form.
 *
 * Guard supports exactly the six ids below; the three framing decoders carry
 * parameters in the additive `framing` service field (DECISIONS064), sent only
 * for those ids. The generated contract type for that field is deliberately
 * loose (`Record<string, unknown>`), so the precise shape below is checked
 * against it at compile time; the payload bytes stay identical.
 */

import type { ServiceInput } from '@/generated/contracts'

export type DecoderId = 'raw' | 'utf8' | 'http' | 'delimiter' | 'fixed_size' | 'length_prefix'

export type FramingInput =
  | { kind: 'delimiter'; delimiter: number[] }
  | { kind: 'fixed_size'; size: number }
  | { kind: 'length_prefix'; offset: number; width: number; little_endian: boolean; includes_header: boolean }

export type FramingProfileInput = { framing: FramingInput; max_frame: number }

/** The generated contract's optional `framing` service field. */
export type ServiceFramingField = NonNullable<ServiceInput['framing']>

/** Compile-time guarantee the local wire shape still fits the contract. */
type FramingFitsContract = FramingProfileInput extends ServiceFramingField ? true : ['framing shape drifted from contracts.d.ts']
const framingFitsContract: FramingFitsContract = true

export interface DecoderOption {
  value: DecoderId
  label: string
  tcp_only: boolean
}

export const DECODER_OPTIONS: DecoderOption[] = [
  { value: 'raw', label: 'Raw bytes — no decoding', tcp_only: false },
  { value: 'utf8', label: 'UTF-8 text', tcp_only: false },
  { value: 'http', label: 'HTTP/1.x · TCP only', tcp_only: true },
  { value: 'delimiter', label: 'Delimiter-framed · TCP only', tcp_only: true },
  { value: 'fixed_size', label: 'Fixed-size frames · TCP only', tcp_only: true },
  { value: 'length_prefix', label: 'Length-prefixed frames · TCP only', tcp_only: true },
]

const FRAMING_DECODER_IDS: readonly DecoderId[] = ['delimiter', 'fixed_size', 'length_prefix']

export function isFramingDecoder(id: string): id is Exclude<DecoderId, 'raw' | 'utf8' | 'http'> {
  return (FRAMING_DECODER_IDS as readonly string[]).includes(id)
}

export function isTcpOnly(id: DecoderId): boolean {
  return DECODER_OPTIONS.find(option => option.value === id)?.tcp_only ?? false
}

export function decoderLabel(id: string): string {
  return DECODER_OPTIONS.find(option => option.value === id)?.label ?? id
}

/** Form state for the framing parameters; only the fields of the selected id are used. */
export interface FramingDraft {
  delimiter_text: string
  max_frame: string
  frame_size: string
  offset: string
  width: '1' | '2' | '4' | '8'
  little_endian: boolean
  includes_header: boolean
}

/** Documented defaults per framing decoder, matching the backend examples. */
export function framingDefaults(id: DecoderId): FramingDraft {
  const base: FramingDraft = {
    delimiter_text: '\\n',
    max_frame: '8192',
    frame_size: '64',
    offset: '0',
    width: '2',
    little_endian: true,
    includes_header: false,
  }
  if (id === 'fixed_size') base.max_frame = '1024'
  if (id === 'length_prefix') base.max_frame = '4096'
  return base
}

const ESCAPES: Record<string, number> = { n: 10, r: 13, t: 9, '0': 0, '\\': 92 }

/**
 * Convert what the operator typed into the delimiter byte array the API
 * expects: escape sequences (`\n`, `\r`, `\t`, `\0`, `\\`, `\xHH`) and any
 * short literal text as UTF-8.
 */
export function parseDelimiter(text: string): { error: string; bytes?: number[] } {
  const bytes: number[] = []
  const encoder = new TextEncoder()
  for (let i = 0; i < text.length; i++) {
    const character = text[i]!
    if (character !== '\\') {
      bytes.push(...encoder.encode(character))
      continue
    }
    const next = text[i + 1]
    if (next === 'x') {
      const hex = text.slice(i + 2, i + 4)
      if (!/^[0-9a-fA-F]{2}$/.test(hex)) return { error: 'Use two hex digits after \\x, e.g. \\x0d.' }
      bytes.push(parseInt(hex, 16))
      i += 3
      continue
    }
    if (next !== undefined && next in ESCAPES) {
      bytes.push(ESCAPES[next]!)
      i++
      continue
    }
    if (next === undefined) return { error: 'A trailing backslash is not a delimiter. Escape it as \\\\.' }
    bytes.push(...encoder.encode(next))
    i++
  }
  if (bytes.length === 0) return { error: 'Enter at least one delimiter byte.' }
  if (bytes.length > 64) return { error: 'Use at most 64 delimiter bytes.' }
  return { error: '', bytes }
}

/** Inverse of `parseDelimiter` so a saved service round-trips into the form. */
export function formatDelimiter(bytes: number[]): string {
  let text = ''
  for (const byte of bytes) {
    if (byte === 10) text += '\\n'
    else if (byte === 13) text += '\\r'
    else if (byte === 9) text += '\\t'
    else if (byte === 0) text += '\\0'
    else if (byte === 92) text += '\\\\'
    else if (byte >= 32 && byte <= 126) text += String.fromCharCode(byte)
    else text += `\\x${byte.toString(16).padStart(2, '0')}`
  }
  return text
}

function wholeNumber(value: string): number | undefined {
  if (!value.trim()) return undefined
  const parsed = Number(value)
  return Number.isInteger(parsed) ? parsed : undefined
}

/** Load the saved framing parameters of an existing service into the draft. */
export function framingDraftFor(id: string, profile: FramingProfileInput): FramingDraft {
  const draft = framingDefaults(isFramingDecoder(id) ? id : 'delimiter')
  draft.max_frame = String(profile.max_frame)
  const framing = profile.framing
  if (framing.kind === 'delimiter') draft.delimiter_text = formatDelimiter(framing.delimiter)
  if (framing.kind === 'fixed_size') draft.frame_size = String(framing.size)
  if (framing.kind === 'length_prefix') {
    draft.offset = String(framing.offset)
    if (framing.width === 1 || framing.width === 2 || framing.width === 4 || framing.width === 8) {
      draft.width = String(framing.width) as FramingDraft['width']
    }
    draft.little_endian = framing.little_endian
    draft.includes_header = framing.includes_header
  }
  return draft
}

/**
 * Human-readable framing validation. Empty when the decoder needs no framing
 * parameters (raw, utf8, http) or every parameter is in range.
 */
export function validateFraming(transport: string, id: string, draft: FramingDraft): string {
  if (isTcpOnly(id as DecoderId) && transport === 'udp') {
    return `${decoderLabel(id)} works on TCP only. Choose a TCP transport or another decoder.`
  }
  if (!isFramingDecoder(id)) return ''
  const maxFrame = wholeNumber(draft.max_frame)
  if (maxFrame === undefined || maxFrame < 1 || maxFrame > 8192) {
    return 'Max frame length must be a whole number between 1 and 8192 bytes.'
  }
  if (id === 'delimiter') {
    const parsed = parseDelimiter(draft.delimiter_text)
    if (parsed.error) return parsed.error
    if (parsed.bytes!.length > maxFrame) return 'The delimiter must fit within the max frame length.'
    return ''
  }
  if (id === 'fixed_size') {
    const size = wholeNumber(draft.frame_size)
    if (size === undefined || size < 1) return 'Frame size must be a whole number of at least 1 byte.'
    if (size > maxFrame) return 'Frame size must be no more than the max frame length.'
    return ''
  }
  const offset = wholeNumber(draft.offset)
  if (offset === undefined || offset < 0) return 'Offset must be a whole number of 0 bytes or more.'
  if (offset + Number(draft.width) > maxFrame) {
    return 'Offset plus the length-field width must not exceed the max frame length.'
  }
  return ''
}

/** The `framing` service field, sent only for the three framing decoder ids. */
export function framingPayload(id: string, draft: FramingDraft): FramingProfileInput | undefined {
  if (!isFramingDecoder(id)) return undefined
  const max_frame = wholeNumber(draft.max_frame) ?? 0
  if (id === 'delimiter') {
    return { framing: { kind: 'delimiter', delimiter: parseDelimiter(draft.delimiter_text).bytes ?? [10] }, max_frame }
  }
  if (id === 'fixed_size') {
    return { framing: { kind: 'fixed_size', size: wholeNumber(draft.frame_size) ?? 1 }, max_frame }
  }
  return {
    framing: {
      kind: 'length_prefix',
      offset: wholeNumber(draft.offset) ?? 0,
      width: Number(draft.width),
      little_endian: draft.little_endian,
      includes_header: draft.includes_header,
    },
    max_frame,
  }
}
