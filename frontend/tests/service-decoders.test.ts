import { describe, expect, test } from 'bun:test'
import {
  DECODER_OPTIONS,
  formatDelimiter,
  framingDraftFor,
  framingDefaults,
  framingPayload,
  parseDelimiter,
  validateFraming,
} from '../src/features/services/decoders'

describe('decoder options', () => {
  test('exactly the decoders Guard supports, framing ones TCP-only', () => {
    expect(DECODER_OPTIONS.map(option => option.value)).toEqual([
      'raw', 'utf8', 'http', 'delimiter', 'fixed_size', 'length_prefix',
    ])
    expect(DECODER_OPTIONS.find(option => option.value === 'http')?.tcp_only).toBe(true)
    expect(DECODER_OPTIONS.find(option => option.value === 'utf8')?.tcp_only).toBe(false)
    expect(DECODER_OPTIONS.find(option => option.value === 'length_prefix')?.tcp_only).toBe(true)
  })
})

describe('delimiter text to bytes', () => {
  test('the default newline parses to the byte array the API expects', () => {
    expect(parseDelimiter('\\n')).toEqual({ error: '', bytes: [10] })
  })

  test('CRLF parses to [13, 10]', () => {
    expect(parseDelimiter('\\r\\n')).toEqual({ error: '', bytes: [13, 10] })
  })

  test('short literal text is UTF-8 encoded', () => {
    expect(parseDelimiter('|')).toEqual({ error: '', bytes: [124] })
    expect(parseDelimiter('}{')).toEqual({ error: '', bytes: [125, 123] })
  })

  test('hex and control escapes work', () => {
    expect(parseDelimiter('\\x0d\\x0a')).toEqual({ error: '', bytes: [13, 10] })
    expect(parseDelimiter('\\t')).toEqual({ error: '', bytes: [9] })
    expect(parseDelimiter('\\0')).toEqual({ error: '', bytes: [0] })
  })

  test('empty and over-long delimiters are refused', () => {
    expect(parseDelimiter('').error).toContain('at least one')
    expect(parseDelimiter('x'.repeat(65)).error).toContain('64')
  })

  test('an invalid hex escape is refused with a usable message', () => {
    expect(parseDelimiter('\\x0').error).toContain('two hex digits')
  })

  test('bytes round-trip back to text for editing', () => {
    expect(formatDelimiter([13, 10])).toBe('\\r\\n')
    expect(formatDelimiter([10])).toBe('\\n')
    expect(formatDelimiter([124])).toBe('|')
    expect(formatDelimiter([0])).toBe('\\0')
    expect(formatDelimiter([0xff])).toBe('\\xff')
    expect(parseDelimiter(formatDelimiter([13, 10, 124, 0, 0xff]))).toEqual({ error: '', bytes: [13, 10, 124, 0, 255] })
  })
})

describe('framing defaults', () => {
  test('documented defaults per framing decoder', () => {
    expect(framingDefaults('delimiter')).toMatchObject({ delimiter_text: '\\n', max_frame: '8192' })
    expect(framingDefaults('fixed_size')).toMatchObject({ frame_size: '64', max_frame: '1024' })
    expect(framingDefaults('length_prefix')).toMatchObject({
      offset: '0', width: '2', little_endian: true, includes_header: false, max_frame: '4096',
    })
  })
})

describe('framing payload', () => {
  test('framing ids send exactly the contract shape', () => {
    expect(framingPayload('delimiter', framingDefaults('delimiter'))).toEqual({
      framing: { kind: 'delimiter', delimiter: [10] },
      max_frame: 8192,
    })
    expect(framingPayload('fixed_size', framingDefaults('fixed_size'))).toEqual({
      framing: { kind: 'fixed_size', size: 64 },
      max_frame: 1024,
    })
    expect(framingPayload('length_prefix', framingDefaults('length_prefix'))).toEqual({
      framing: { kind: 'length_prefix', offset: 0, width: 2, little_endian: true, includes_header: false },
      max_frame: 4096,
    })
  })

  test('raw, utf8 and http never send a framing field', () => {
    expect(framingPayload('raw', framingDefaults('delimiter'))).toBeUndefined()
    expect(framingPayload('utf8', framingDefaults('delimiter'))).toBeUndefined()
    expect(framingPayload('http', framingDefaults('delimiter'))).toBeUndefined()
  })

  test('editing an existing service loads its saved values', () => {
    const draft = framingDraftFor('delimiter', {
      framing: { kind: 'delimiter', delimiter: [13, 10] },
      max_frame: 4096,
    })
    expect(draft).toMatchObject({ delimiter_text: '\\r\\n', max_frame: '4096' })
    expect(framingPayload('delimiter', draft)).toEqual({
      framing: { kind: 'delimiter', delimiter: [13, 10] },
      max_frame: 4096,
    })

    const lengthDraft = framingDraftFor('length_prefix', {
      framing: { kind: 'length_prefix', offset: 4, width: 4, little_endian: false, includes_header: true },
      max_frame: 2048,
    })
    expect(lengthDraft).toMatchObject({ offset: '4', width: '4', little_endian: false, includes_header: true, max_frame: '2048' })
  })
})

describe('framing validation', () => {
  test('non-framing decoders validate cleanly on TCP; raw and utf8 also on UDP', () => {
    for (const id of ['raw', 'utf8', 'http']) {
      expect(validateFraming('tcp', id, framingDefaults('delimiter'))).toBe('')
    }
    expect(validateFraming('udp', 'raw', framingDefaults('delimiter'))).toBe('')
    expect(validateFraming('udp', 'utf8', framingDefaults('delimiter'))).toBe('')
  })

  test('TCP-only decoders are refused on UDP with a clear message', () => {
    expect(validateFraming('udp', 'delimiter', framingDefaults('delimiter'))).toContain('TCP')
    expect(validateFraming('udp', 'fixed_size', framingDefaults('fixed_size'))).toContain('TCP')
    expect(validateFraming('udp', 'length_prefix', framingDefaults('length_prefix'))).toContain('TCP')
    expect(validateFraming('udp', 'http', framingDefaults('delimiter'))).toContain('TCP')
    expect(validateFraming('tcp', 'delimiter', framingDefaults('delimiter'))).toBe('')
  })

  test('frame limits match the domain rules', () => {
    expect(validateFraming('tcp', 'fixed_size', { ...framingDefaults('fixed_size'), frame_size: '2048' })).toContain('max frame length')
    expect(validateFraming('tcp', 'fixed_size', { ...framingDefaults('fixed_size'), frame_size: '0' })).toContain('at least 1')
    expect(validateFraming('tcp', 'delimiter', { ...framingDefaults('delimiter'), max_frame: '0' })).toContain('1 and 8192')
    expect(validateFraming('tcp', 'delimiter', { ...framingDefaults('delimiter'), max_frame: '8193' })).toContain('1 and 8192')
    expect(validateFraming('tcp', 'length_prefix', { ...framingDefaults('length_prefix'), offset: '8', width: '8', max_frame: '12' })).toContain('max frame length')
    expect(validateFraming('tcp', 'length_prefix', { ...framingDefaults('length_prefix'), offset: 'not-a-number' })).toContain('whole number')
    expect(validateFraming('tcp', 'length_prefix', { ...framingDefaults('length_prefix'), max_frame: '2048' })).toBe('')
  })
})
