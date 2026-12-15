/** Flat filter rows: one regex over the selected inspection scope, with a free-text tag. */
import type { Expression } from './ruleBuilder'
import { isGuardInline, supportsDropPacket, type ServiceBackendInfo } from './inspection'

export type RowDirection = 'both' | 'client_to_server' | 'server_to_client'
export const ROW_FIELD = 'stream.text'

export interface FilterRow {
  pattern: string
  direction: RowDirection
}

function isObject(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value)
}

/** Reads a row out of a saved expression; anything richer is not a row. */
export function rowFromExpression(expression: Expression | null | undefined): FilterRow | null {
  if (!isObject(expression)) return null
  let node: Record<string, unknown> = expression
  let direction: RowDirection = 'both'
  if (node.scoped !== undefined) {
    if (node.direction !== 'client_to_server' && node.direction !== 'server_to_client') return null
    if (!isObject(node.scoped)) return null
    direction = node.direction
    node = node.scoped
  }
  if (node.field !== ROW_FIELD || node.op !== 'regex') return null
  const value = node.value
  if (!isObject(value) || value.type !== 'string' || typeof value.value !== 'string') return null
  return { pattern: value.value, direction }
}

/** Builds the stored expression for a row. */
export function expressionFromRow(row: FilterRow): Expression {
  const predicate = { field: ROW_FIELD, op: 'regex', value: { type: 'string', value: row.pattern } }
  return row.direction === 'both' ? predicate : { direction: row.direction, scoped: predicate }
}

/** HTTP services answer a block with a status; other transports drop. */
export function defaultActionType(protocolId: string, transport: string, inline = false): string {
  if (inline) return 'drop_packet'
  if (protocolId === 'http') return 'block'
  return transport === 'udp' ? 'drop_datagram' : 'drop_connection'
}

export interface ActionService { protocol_id: string; transport: string; backend?: ServiceBackendInfo }

/** A service is a Guard data-plane service when Core reports a guard backend. */
export function isGuardBackend(backend: ServiceBackendInfo | undefined): boolean {
  return backend?.kind === 'guard'
}

/**
 * Defaults for a new rule. Guard services cannot honor HTTP status blocks,
 * TCP connection close or UDP datagram drop, so a Guard service starts with
 * Alert and, for non-INLINE (observe) services, Shadow mode. INLINE services
 * keep Drop packet / Enforce and legacy services keep the historical defaults.
 */
export function defaultActionTypeFor(service: ActionService): string {
  if (isGuardBackend(service.backend)) return isGuardInline(service.backend) ? 'drop_packet' : 'alert'
  return defaultActionType(service.protocol_id, service.transport)
}

export function defaultModeFor(service: ActionService): 'shadow' | 'enforce' {
  return isGuardBackend(service.backend) && !isGuardInline(service.backend) ? 'shadow' : 'enforce'
}

/**
 * Whether the rule action can be applied by every selected backend. Guard
 * services support observe/tag actions and, on INLINE, packet drop; legacy
 * services (no backend information) keep every historical action.
 */
export function actionSupported(actionType: string, backends: Array<ServiceBackendInfo | undefined>): boolean {
  const guard = backends.length > 0 && backends.every(isGuardBackend)
  if (!guard) return true
  if (actionType === 'drop_packet') return supportsDropPacket(backends)
  return ['alert', 'log', 'allow', 'tag'].includes(actionType)
}

/** Escapes a literal string so it matches verbatim as a regular expression. */
export function escapeRegex(literal: string): string {
  return literal.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
}

/** Filters shown for one service; an empty id means every service. */
export function visibleFilters<T extends { service_id: string; additional_service_ids?: string[] }>(rules: T[], serviceId: string): T[] {
  if (!serviceId) return rules
  return rules.filter(rule => rule.service_id === serviceId || (rule.additional_service_ids ?? []).includes(serviceId))
}

/** Total hits per service, counting a shared rule once for each of its services. */
export function hitsByService(rules: Array<{ service_id: string; additional_service_ids?: string[]; hit_count: number }>): Record<string, number> {
  const totals: Record<string, number> = {}
  for (const rule of rules) {
    for (const id of [rule.service_id, ...(rule.additional_service_ids ?? [])]) totals[id] = (totals[id] ?? 0) + rule.hit_count
  }
  return totals
}
