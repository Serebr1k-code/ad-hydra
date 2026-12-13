import { describe, expect, it } from 'bun:test'
import {
  actorKindLabel,
  applyStatusLabel,
  decoderShortLabel,
  flagCategoryLabel,
  flagSortLabel,
  humanizeCode,
  inspectionModeLabel,
  messageKindLabel,
  onOffLabel,
  triageLabel,
  yesNoLabel,
} from './labels'

describe('applyStatusLabel', () => {
  it('maps every documented snapshot apply state', () => {
    expect(applyStatusLabel('applied')).toBe('Applied to Guard')
    expect(applyStatusLabel('pending')).toBe('Waiting for Guard')
    expect(applyStatusLabel('error')).toBe('Apply failed')
  })
  it('keeps an unknown code readable instead of hiding it', () => {
    expect(applyStatusLabel('deferred')).toBe('deferred')
    expect(applyStatusLabel('')).toBe('')
    expect(applyStatusLabel(null)).toBe('')
  })
})

describe('inspectionModeLabel', () => {
  it('uses the plain mode names', () => {
    expect(inspectionModeLabel('observe')).toBe('Observe')
    expect(inspectionModeLabel('inline')).toBe('Inline')
    expect(inspectionModeLabel('strict_response')).toBe('Strict response')
    expect(inspectionModeLabel(undefined)).toBe('Not set')
  })
})

describe('decoderShortLabel', () => {
  it('names the built-in decoders', () => {
    expect(decoderShortLabel('raw')).toBe('Raw bytes')
    expect(decoderShortLabel('utf8')).toBe('UTF-8 text')
    expect(decoderShortLabel('http')).toBe('HTTP')
    expect(decoderShortLabel('delimiter')).toBe('Delimiter frames')
    expect(decoderShortLabel('fixed_size')).toBe('Fixed-size frames')
    expect(decoderShortLabel('length_prefix')).toBe('Length-prefixed frames')
    expect(decoderShortLabel('transfer')).toBe('Bytes read')
  })
  it('falls back to a readable raw id', () => {
    expect(decoderShortLabel('quic')).toBe('quic')
  })
})

describe('messageKindLabel', () => {
  it('names the known message kinds', () => {
    expect(messageKindLabel('http_request', 'http')).toBe('HTTP request')
    expect(messageKindLabel('http_response', 'http')).toBe('HTTP response')
    expect(messageKindLabel('frame', 'delimiter')).toBe('Framed data')
    expect(messageKindLabel('frame_error', 'fixed_size')).toBe('Framing problem')
    expect(messageKindLabel('byte_summary', 'transfer')).toBe('Bytes read')
  })
  it('falls back to the decoder when the type is empty or unknown', () => {
    expect(messageKindLabel('', 'utf8')).toBe('UTF-8 text')
    expect(messageKindLabel('future_kind', 'raw')).toBe('future kind')
  })
})

describe('flag labels', () => {
  it('names the flag sources', () => {
    expect(flagCategoryLabel('captured')).toBe('Captured in traffic')
    expect(flagCategoryLabel('farm')).toBe('From a Farm run')
    expect(flagCategoryLabel('unknown')).toBe('Unrecognized source')
    expect(flagCategoryLabel('')).toBe('Unspecified')
  })
  it('names the triage outcomes', () => {
    expect(triageLabel('own_exposed')).toBe('Own service exposed')
    expect(triageLabel('dismissed')).toBe('Dismissed')
    expect(triageLabel('captured')).toBe('Marked captured')
    expect(triageLabel(null)).toBe('')
  })
  it('names the sort keys', () => {
    expect(flagSortLabel('created_at')).toBe('Time found')
    expect(flagSortLabel('category')).toBe('Source')
    expect(flagSortLabel('value')).toBe('Flag text')
    expect(flagSortLabel('other')).toBe('other')
  })
})

describe('actorKindLabel', () => {
  it('names the known actor kinds', () => {
    expect(actorKindLabel('user')).toBe('Signed-in user')
    expect(actorKindLabel('cli')).toBe('CLI')
    expect(actorKindLabel('system')).toBe('System')
    expect(actorKindLabel('farm')).toBe('Farm run')
  })
  it('keeps unknown actor kinds readable', () => {
    expect(actorKindLabel('webhook')).toBe('webhook')
    expect(actorKindLabel(undefined)).toBe('—')
  })
})

describe('boolean setting labels', () => {
  it('renders raw booleans as words, never as true/false', () => {
    expect(yesNoLabel(true)).toBe('Yes')
    expect(yesNoLabel(false)).toBe('No')
    expect(onOffLabel(true)).toBe('On')
    expect(onOffLabel(false)).toBe('Off')
    expect(yesNoLabel(undefined)).toBe('—')
  })
})

describe('humanizeCode', () => {
  it('is the readable fallback for unknown codes', () => {
    expect(humanizeCode('some_new_code')).toBe('some new code')
    expect(humanizeCode('service.update')).toBe('service update')
  })
})
