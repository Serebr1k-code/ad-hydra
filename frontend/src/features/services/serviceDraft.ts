/**
 * Service payloads for the simple Add/Edit form (operator amendment, 2026-12-15).
 *
 * A new service is always enabled, keeps its history and starts in Inline mode
 * with "allow when Guard cannot inspect": blocking is possible, but nothing is
 * blocked until an Enforce rule with a Drop action exists.
 *
 * An edit sends the fields the form shows and carries every other stored field
 * over unchanged, so renaming a service never changes its mode, history, relay
 * or framing.
 */
import type { BackendInput, ServiceInput } from '@/generated/contracts'
import { DECODER_OPTIONS, type DecoderId, type FramingProfileInput } from './decoders'
import type { RelayInput } from './relay'

export interface ServiceDraft {
  name: string
  color?: string | null
  interface: string
  address: string
  port: number
  transport: 'tcp' | 'udp'
  decoder: DecoderId
}

/** What the Advanced section of the edit form may change; absent keys stay as stored. */
export interface AdvancedDraft {
  enabled?: boolean
  retain_history?: boolean
  inspection_mode?: 'observe' | 'shadow' | 'fast' | 'inline'
  on_unavailable?: 'allow' | 'deny'
}

export type StoredService = Omit<ServiceInput, 'expected_revision' | 'framing'> & {
  id?: string
  name?: string
  framing?: FramingProfileInput
  relay?: RelayInput
}

type GuardBackend = Extract<BackendInput, { kind: 'guard' }>

const TYPE_WORDS: Record<DecoderId, string> = {
  http: 'HTTP',
  utf8: 'Text',
  raw: 'Raw',
  delimiter: 'Framed',
  fixed_size: 'Framed',
  length_prefix: 'Framed',
}

/** The colour menu's "Automatic" entry. Menus reject empty values, so this sentinel stands in for "no colour". */
export const AUTOMATIC_COLOR = 'auto'

/** The value for `PUT /services/{id}/color`: `null` resets to the automatic colour. */
export function colorPayload(value: string): string | null {
  return /^#[0-9a-f]{6}$/i.test(value) ? value.toLowerCase() : null
}

export function draftName(draft: ServiceDraft): string {
  const typed = draft.name.trim()
  if (typed) return typed
  return `${TYPE_WORDS[draft.decoder]} · ${draft.address}:${draft.port}`
}

/** Refuse a decoder the chosen transport cannot carry, with the reason shown. */
export function decoderTransportError(draft: Pick<ServiceDraft, 'transport' | 'decoder'>): string {
  const option = DECODER_OPTIONS.find(item => item.value === draft.decoder)
  if (draft.transport === 'udp' && option?.tcp_only) {
    return `${option.label} is TCP only. Choose TCP or another decoder.`
  }
  return ''
}

/** The single interface/address/port the simple form edits, read from a stored scope. */
export function scopeOf(stored: StoredService): { interface: string; address: string; port: number } {
  const backend = stored.backend
  if (backend?.kind !== 'guard') return { interface: '', address: '', port: 0 }
  return {
    interface: backend.interfaces[0] ?? '',
    address: backend.local_addresses[0] ?? '',
    port: backend.service_ports[0] ?? 0,
  }
}

/** True when the stored scope has more than the one entry the simple form shows. */
export function hasWiderScope(stored: StoredService): boolean {
  const backend = stored.backend
  if (backend?.kind !== 'guard') return false
  return (
    backend.interfaces.length > 1 ||
    backend.local_addresses.length > 1 ||
    backend.service_ports.length > 1
  )
}

function storedGuard(stored: StoredService): GuardBackend {
  return stored.backend?.kind === 'guard'
    ? { ...stored.backend }
    : {
        kind: 'guard',
        interfaces: [],
        local_addresses: [],
        service_ports: [],
        inspection_mode: 'inline',
        on_unavailable: 'allow',
      }
}

/** A service payload with the typed framing field (the generated type is deliberately loose). */
export type ServicePayload = Omit<ServiceInput, 'expected_revision' | 'framing'> & {
  name: string
  framing?: FramingProfileInput
}

export function newServicePayload(
  draft: ServiceDraft,
  framing: FramingProfileInput | undefined,
): ServicePayload {
  const error = decoderTransportError(draft)
  if (error) throw new Error(error)
  const backend: GuardBackend = {
    kind: 'guard',
    interfaces: [draft.interface],
    local_addresses: [draft.address],
    service_ports: [draft.port],
    inspection_mode: 'inline',
    on_unavailable: 'allow',
  }
  const payload: ServicePayload = {
    name: draftName(draft),
    transport: draft.transport,
    protocol_id: draft.decoder,
    enabled: true,
    retain_history: true,
    backend,
  }
  if (framing) payload.framing = framing
  return payload
}

/**
 * The edit payload. The simple form shows one interface, address and port; when
 * the stored scope is wider and the operator did not change those fields, the
 * whole stored scope is kept. Only a changed field replaces the list.
 */
/** The fields Core's `ServiceInput` accepts. It has `deny_unknown_fields`, and a list row carries runtime metadata (colour, revisions, authors, hit counts) that must never be sent back. */
const SERVICE_FIELDS = ['name', 'transport', 'protocol_id', 'enabled', 'retain_history', 'backend', 'framing', 'relay'] as const

/** Only the service's own fields, copied from a stored row. */
function serviceFields(stored: StoredService): StoredService {
  const picked: Record<string, unknown> = {}
  for (const key of SERVICE_FIELDS) {
    if (stored[key] !== undefined) picked[key] = stored[key]
  }
  return picked as StoredService
}

export function editServicePayload(
  draft: ServiceDraft,
  stored: StoredService,
  advanced: AdvancedDraft,
): ServicePayload {
  const error = decoderTransportError(draft)
  if (error) throw new Error(error)
  const backend = storedGuard(stored)
  const shown = scopeOf(stored)
  const wider = hasWiderScope(stored)
  // Each list changes only when its own field changed; the other lists, and
  // any extra entries the simple form does not show, stay as stored.
  if (!wider || draft.interface !== shown.interface) backend.interfaces = [draft.interface]
  if (!wider || draft.address !== shown.address) backend.local_addresses = [draft.address]
  if (!wider || draft.port !== shown.port) backend.service_ports = [draft.port]
  if (advanced.inspection_mode) backend.inspection_mode = advanced.inspection_mode
  if (advanced.on_unavailable) backend.on_unavailable = advanced.on_unavailable
  const payload: ServicePayload = {
    ...serviceFields(stored),
    name: draftName(draft),
    transport: draft.transport,
    protocol_id: draft.decoder,
    enabled: advanced.enabled ?? stored.enabled,
    retain_history: advanced.retain_history ?? stored.retain_history,
    backend,
  }
  if (stored.framing && isFraming(draft.decoder)) payload.framing = stored.framing
  else delete payload.framing
  return payload
}

/** The stored service with `enabled` toggled and nothing else changed. */
export function pauseResumePayload(stored: StoredService, enabled: boolean): ServicePayload {
  const rest = serviceFields(stored)
  // The request requires a name; an unnamed legacy service is sent under its id.
  return { ...rest, name: rest.name ?? stored.id ?? '', enabled }
}

function isFraming(id: string): boolean {
  return id === 'delimiter' || id === 'fixed_size' || id === 'length_prefix'
}
