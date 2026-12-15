/**
 * Per-service mirroring for the service edit form (operator amendment,
 * 2026-12-15). Reuses the existing mirroring API; this module never talks to
 * Guard. One service owns at most one policy here. A policy that covers several
 * services belongs to the Mirroring page and is never rewritten from here.
 */
import { defaultLimits, type DestinationView, type PolicyInput } from '@/features/mirroring/contract'
import type { MirroringApi } from '@/features/mirroring/mirroringApi'
export type { DestinationView, PolicyInput } from '@/features/mirroring/contract'

export interface ServiceMirrorState {
  enabled: boolean
  policyId?: string
  /** The service's policy also selects other services; only the Mirroring page edits it. */
  shared: boolean
  destinations: DestinationView[]
}

export async function loadServiceMirror(api: MirroringApi, serviceId: string): Promise<ServiceMirrorState> {
  const [destinations, policies] = await Promise.all([api.listDestinations(), api.listPolicies()])
  const mine = policies.policies.find(policy => policy.selection.service_ids.includes(serviceId))
  return {
    enabled: Boolean(mine?.enabled),
    policyId: mine?.id,
    shared: Boolean(mine && mine.selection.service_ids.length > 1),
    destinations: destinations.destinations.filter(destination => destination.enabled),
  }
}

/** The one policy this form creates: metadata only, both directions, default limits. */
export function serviceMirrorPolicy(serviceId: string, serviceName: string, destinationId: string): PolicyInput {
  return {
    name: serviceName,
    enabled: true,
    selection: {
      service_ids: [serviceId],
      directions: ['client_to_server', 'server_to_client'],
      local_ports: [],
      remote_ports: [],
    },
    capture_level: 'metadata_only',
    redaction: { kind: 'metadata_only' },
    destination_id: destinationId,
    limits: defaultLimits(),
    expected_revision: 0,
  }
}

/**
 * Apply the switch. Returns an operator-facing message, or `undefined` on success.
 * Turning mirroring off disables the policy; it never deletes it.
 */
export async function applyServiceMirror(
  api: MirroringApi,
  serviceId: string,
  serviceName: string,
  want: boolean,
  destinationId: string,
  current: ServiceMirrorState,
): Promise<string | undefined> {
  if (current.shared) {
    return 'This service shares a mirror policy with several other services. Change it on the Mirroring page.'
  }
  const latest = (await api.listPolicies()).policies.find(policy => policy.id === current.policyId)
  if (!want) {
    if (!latest?.enabled) return undefined
    await api.togglePolicy(latest.id, false, latest.desired_revision)
    return undefined
  }
  if (!latest && !destinationId) {
    return 'There is no mirror destination yet. Add one on the Mirroring page, then enable mirroring here.'
  }
  if (!destinationId) return 'Choose a mirror destination.'
  if (!latest) {
    await api.createPolicy(serviceMirrorPolicy(serviceId, serviceName, destinationId))
    return undefined
  }
  if (latest.destination_id !== destinationId) {
    await api.updatePolicy(latest.id, { ...serviceMirrorPolicy(serviceId, serviceName, destinationId), expected_revision: latest.desired_revision })
    return undefined
  }
  if (!latest.enabled) await api.togglePolicy(latest.id, true, latest.desired_revision)
  return undefined
}
