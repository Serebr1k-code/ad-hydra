/**
 * Traffic handling for the service form: capture in place (today's behaviour,
 * no extra field) or relay to another host with optional fake-flag
 * substitution. The Core contract is an optional `relay` object on the service
 * body (`docs/superpowers/specs/2026-12-13-relay-with-fake-flags-design.md`).
 *
 * The generated contract type for that field is deliberately loose
 * (`Record<string, unknown>`), so the precise shape below is checked against it
 * at compile time; the payload bytes stay identical.
 */

import type { ServiceInput } from '@/generated/contracts'

export type RelayMode = 'capture' | 'relay'

/** Snake_case strings exactly as Core validates them. */
export type FlagSubstitution = 'none' | 'responses' | 'both'

export type RelayInput = { host: string; port: number; substitute: FlagSubstitution }

/** The generated contract's optional `relay` service field. */
export type ServiceRelayField = NonNullable<ServiceInput['relay']>

/** Compile-time guarantee the local wire shape still fits the contract. */
type RelayFitsContract = RelayInput extends ServiceRelayField ? true : ['relay shape drifted from contracts.d.ts']
const relayFitsContract: RelayFitsContract = true

export interface RelayDraft {
  mode: RelayMode
  host: string
  port: string
  substitute: FlagSubstitution
}

export const RELAY_SUBSTITUTION_OPTIONS: { value: FlagSubstitution; label: string }[] = [
  { value: 'none', label: 'Off' },
  { value: 'responses', label: 'In responses only' },
  { value: 'both', label: 'In both directions' },
]

export const RELAY_NOTICE =
  'Relay works through a firewall rule: Guard redirects traffic arriving for the service port to its own relay listener, so the service can keep listening on its port as it is.'

/** Load an existing service's relay state, defaulting to capture in place. */
export function relayDraft(relay?: { host?: string; port?: number; substitute?: string } | null): RelayDraft {
  if (!relay || typeof relay.host !== 'string' || relay.host === '' || typeof relay.port !== 'number') {
    return { mode: 'capture', host: '', port: '', substitute: 'responses' }
  }
  const substitute: FlagSubstitution =
    relay.substitute === 'none' || relay.substitute === 'both' || relay.substitute === 'responses'
      ? relay.substitute
      : 'responses'
  return { mode: 'relay', host: relay.host, port: String(relay.port), substitute }
}

function wholeNumber(value: string): number | undefined {
  if (!value.trim()) return undefined
  const parsed = Number(value)
  return Number.isInteger(parsed) ? parsed : undefined
}

/** Human-readable relay validation; empty when capture in place is selected. */
export function validateRelay(draft: RelayDraft): string {
  if (draft.mode !== 'relay') return ''
  const host = draft.host.trim()
  if (!host) return 'Enter the destination host the real service runs on.'
  if (new TextEncoder().encode(host).length > 253) return 'The destination host must be at most 253 bytes.'
  const port = wholeNumber(draft.port)
  if (port === undefined) return 'Destination port must be a whole number.'
  if (port < 1 || port > 65535) return 'Destination port must be between 1 and 65535.'
  return ''
}

/** The optional `relay` service field; `undefined` means capture in place. */
export function relayPayload(draft: RelayDraft): RelayInput | undefined {
  if (draft.mode !== 'relay') return undefined
  return {
    host: draft.host.trim(),
    port: wholeNumber(draft.port) ?? 0,
    substitute: draft.substitute,
  }
}
