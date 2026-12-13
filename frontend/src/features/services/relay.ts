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
  /**
   * Kept stringly-typed on purpose: Vue's `v-model` on an `<input type="number">`
   * yields a number, so every helper below accepts both and never assumes a
   * string method exists. The wire value is always a number.
   */
  port: string | number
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
export function relayDraft(relay?: { host?: string; port?: number | string; substitute?: string } | null): RelayDraft {
  if (!relay || typeof relay.host !== 'string' || relay.host === '' || !isWholeNumber(relay.port)) {
    return { mode: 'capture', host: '', port: '', substitute: 'responses' }
  }
  const substitute: FlagSubstitution =
    relay.substitute === 'none' || relay.substitute === 'both' || relay.substitute === 'responses'
      ? relay.substitute
      : 'responses'
  return { mode: 'relay', host: relay.host, port: String(relay.port), substitute }
}

/** Accepts the number a `type="number"` input emits and any text the operator typed. */
function isWholeNumber(value: string | number | undefined): boolean {
  return parsePort(value) !== undefined
}

/** The port as a finite whole number, or `undefined` when empty or malformed. */
function parsePort(value: string | number | undefined): number | undefined {
  if (typeof value === 'number') return Number.isInteger(value) && Number.isFinite(value) ? value : undefined
  if (typeof value !== 'string' || !value.trim()) return undefined
  const parsed = Number(value)
  return Number.isInteger(parsed) && Number.isFinite(parsed) ? parsed : undefined
}

/** Human-readable relay validation; empty when capture in place is selected. */
export function validateRelay(draft: RelayDraft): string {
  if (draft.mode !== 'relay') return ''
  const host = typeof draft.host === 'string' ? draft.host.trim() : ''
  if (!host) return 'Enter the relay destination host.'
  if (new TextEncoder().encode(host).length > 253) return 'The relay destination host must be at most 253 bytes.'
  if (parsePort(draft.port) === undefined) return 'Enter the relay port (1–65535)'
  const port = parsePort(draft.port)!
  if (port < 1 || port > 65535) return 'The relay port must be between 1 and 65535.'
  return ''
}

/** The optional `relay` service field; `undefined` means capture in place or an invalid draft. */
export function relayPayload(draft: RelayDraft): RelayInput | undefined {
  if (draft.mode !== 'relay') return undefined
  // An invalid draft must never reach the wire as a silently-degraded relay
  // block (for example port 0); `validateRelay` blocks the save instead.
  if (validateRelay(draft) !== '') return undefined
  return {
    host: draft.host.trim(),
    port: parsePort(draft.port)!,
    substitute: draft.substitute,
  }
}
