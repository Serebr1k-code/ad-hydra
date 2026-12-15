/**
 * Minimal desktop service creation (December 2026 operator walkthrough).
 *
 * One network choice (interface + exact local address), one port and one
 * traffic type generate the whole service: an auto-generated name, Guard
 * observe mode, "allow when Guard cannot inspect" and retained history. The
 * choices come from the Guard inventory reported through
 * `GET /system/guard` (`GuardCapability.capture_networks`); when that
 * inventory is missing or empty the form falls back to one exact manual pair.
 * There is deliberately no wildcard anywhere: an empty choice list is a manual
 * entry, never `0.0.0.0`.
 */

import type { BackendInput, ServiceInput } from '@/generated/contracts'
import type { CaptureNetwork } from '@/shared/guard'

/** The five desktop traffic types. HTTP implies TCP. */
export type QuickServiceType = 'http' | 'text_tcp' | 'text_udp' | 'raw_tcp' | 'raw_udp'

export interface QuickServiceTypeOption {
  value: QuickServiceType
  label: string
}

export const QUICK_SERVICE_TYPES: QuickServiceTypeOption[] = [
  { value: 'http', label: 'HTTP' },
  { value: 'text_tcp', label: 'Text · TCP' },
  { value: 'text_udp', label: 'Text · UDP' },
  { value: 'raw_tcp', label: 'Raw bytes · TCP' },
  { value: 'raw_udp', label: 'Raw bytes · UDP' },
]

export function isQuickServiceType(value: unknown): value is QuickServiceType {
  return typeof value === 'string' && QUICK_SERVICE_TYPES.some(option => option.value === value)
}

/** Transport and decoder implied by the traffic type; HTTP is TCP only. */
export function quickTypeParts(type: QuickServiceType): {
  transport: 'tcp' | 'udp'
  protocol_id: 'http' | 'utf8' | 'raw'
} {
  switch (type) {
    case 'http': return { transport: 'tcp', protocol_id: 'http' }
    case 'text_tcp': return { transport: 'tcp', protocol_id: 'utf8' }
    case 'text_udp': return { transport: 'udp', protocol_id: 'utf8' }
    case 'raw_tcp': return { transport: 'tcp', protocol_id: 'raw' }
    case 'raw_udp': return { transport: 'udp', protocol_id: 'raw' }
  }
}

/** One exact interface/address choice for the Add service dialog. */
export interface QuickChoice {
  interface: string
  address: string
}

const MAX_INTERFACE_NAME_BYTES = 15

/** A plain Linux interface name: short, no whitespace, no `/`. */
export function isValidInterfaceName(name: string): boolean {
  return (
    name.length > 0 &&
    new TextEncoder().encode(name).length <= MAX_INTERFACE_NAME_BYTES &&
    !/[\s/*,\x00-\x1f\x7f]/.test(name)
  )
}

/** The current Guard Observe classifier captures IPv4 only. */
export function isConcreteLocalAddress(address: string): boolean {
  const parts = address.split('.')
  if (parts.length !== 4 || !parts.every(part => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255)) return false
  const first = Number(parts[0])
  return first > 0 && first < 224 && first !== 127 && !address.startsWith('169.254.')
}

/**
 * The choices offered by the Add service dialog: Guard's discovered pairs,
 * malformed rows dropped, duplicates collapsed and wildcards removed. An
 * empty result means the dialog falls back to one exact manual pair.
 */
export function quickChoices(networks: CaptureNetwork[] | undefined): QuickChoice[] {
  if (!networks) return []
  return dedupeChoices(networks).filter(row => isConcreteLocalAddress(row.address))
}

function dedupeChoices(networks: readonly unknown[]): QuickChoice[] {
  const rows: QuickChoice[] = []
  const seen = new Set<string>()
  for (const item of networks) {
    if (item === null || typeof item !== 'object') continue
    const row = item as Record<string, unknown>
    const name = typeof row.interface === 'string' ? row.interface : ''
    const address = typeof row.address === 'string' ? row.address : ''
    if (!isValidInterfaceName(name) || !address) continue
    const key = `${name}\u0000${address}`
    if (seen.has(key)) continue
    seen.add(key)
    rows.push({ interface: name, address })
  }
  return rows
}

/**
 * The preselected network choice. A single discovered pair is chosen
 * automatically; with several, require a choice; with none, the form
 * asks for an exact manual pair.
 */
export function defaultQuickChoice(choices: QuickChoice[]): QuickChoice | undefined {
  return choices.length === 1 ? choices[0] : undefined
}

const TYPE_WORDS: Record<QuickServiceType, string> = {
  http: 'HTTP',
  text_tcp: 'Text TCP',
  text_udp: 'Text UDP',
  raw_tcp: 'TCP',
  raw_udp: 'UDP',
}

/** The generated service label, e.g. `HTTP · 192.0.2.1:24005`. */
export function autoServiceName(type: QuickServiceType, address: string, port: number): string {
  return `${TYPE_WORDS[type]} · ${address}:${port}`
}

/** One-line preview of what saving will create. */
export function quickSummary(type: QuickServiceType, address: string, port: number): string {
  return autoServiceName(type, address, port)
}

/** Invalid port text, or an empty string when the port is usable. */
export function validateQuickPort(value: string): string {
  const trimmed = value.trim()
  if (!trimmed) return 'Enter a service port from 1 to 65535.'
  const port = Number(trimmed)
  if (!/^\d+$/.test(trimmed) || port < 1 || port > 65535) {
    return 'The service port must be a whole number from 1 to 65535.'
  }
  return ''
}

export interface QuickDraftValidation {
  port: number
  choice: QuickChoice
}

/**
 * Validate the desktop draft. `manual` carries the exact pair typed by the
 * operator when the Guard inventory is unavailable; it must be a concrete
 * interface/address pair — a wildcard is refused, never widened.
 */
export function validateQuickDraft(
  choice: QuickChoice | undefined,
  portText: string,
  manual?: { interface: string; address: string },
): { error: string; value?: QuickDraftValidation } {
  if (!choice && !manual) return { error: 'Select the interface and local IP the service listens on.' }
  if (!choice && manual) {
    const name = manual.interface.trim()
    const address = manual.address.trim()
    if (!isValidInterfaceName(name)) return { error: 'Enter a valid Linux interface name.' }
    if (!isConcreteLocalAddress(address)) {
      return { error: 'Enter the local IPv4 address on this interface. (S02)' }
    }
    choice = { interface: name, address }
  }
  const portError = validateQuickPort(portText)
  if (portError) return { error: portError }
  const port = Number(portText.trim())
  return { error: '', value: { port, choice: choice! } }
}

/**
 * The service created by the desktop dialog: auto-generated name, enabled,
 * history retained, Guard observe mode and "allow" when Guard cannot inspect.
 * The caller adds `expected_revision` before POSTing.
 */
export function quickServicePayload(
  choice: QuickChoice,
  port: number,
  type: QuickServiceType,
): Omit<ServiceInput, 'expected_revision'> & { name: string } {
  const { transport, protocol_id } = quickTypeParts(type)
  const backend: Extract<BackendInput, { kind: 'guard' }> = {
    kind: 'guard',
    interfaces: [choice.interface],
    local_addresses: [choice.address],
    service_ports: [port],
    inspection_mode: 'observe',
    on_unavailable: 'allow',
  }
  return {
    name: autoServiceName(type, choice.address, port),
    transport,
    protocol_id,
    enabled: true,
    retain_history: true,
    backend,
  }
}

export type ServiceStatusTone = 'ready' | 'starting' | 'off' | 'error'

/**
 * Plain per-service state for the list and the after-activation card. Ready
 * is claimed only once Guard actually applied the service; while the apply is
 * pending the row says "Starting…", and a reported apply error is named.
 */
export function serviceStatusLabel(
  service: { enabled: boolean; applied_enabled: boolean | null },
  applyError: string | null | undefined,
): { text: string; tone: ServiceStatusTone } {
  if (!service.enabled) return { text: 'Off', tone: 'off' }
  if (service.applied_enabled === true) return { text: 'Ready', tone: 'ready' }
  if (applyError) return { text: 'Not started — see the error above', tone: 'error' }
  return { text: 'Starting…', tone: 'starting' }
}
