import { describe, expect, test } from 'bun:test'
import { defaultLimits, type DestinationView, type PoliciesResponse, type PolicyInput, type PolicyView } from '@/features/mirroring/contract'
import type { MirroringApi } from '@/features/mirroring/mirroringApi'
import { applyServiceMirror, loadServiceMirror, serviceMirrorPolicy } from './serviceMirroring'

// Built on the real contract types: a wrong field name fails the typecheck,
// not just a test.
const dest: DestinationView = {
  id: 'dest-1', name: 'Collector', kind: 'tcp', target_id: 'collector-1', enabled: true,
  desired_revision: 1, created_by: 'u', created_at: '2026-12-15T00:00:00Z', updated_at: '2026-12-15T00:00:00Z',
} as unknown as DestinationView

function policy(over: Partial<PolicyView> = {}): PolicyView {
  return {
    id: 'pol-1', name: 'Shop', enabled: false, selection: { service_ids: ['svc'], directions: ['client_to_server', 'server_to_client'], local_ports: [], remote_ports: [] },
    destination_id: 'dest-1', capture_level: 'metadata_only', desired_revision: 3, created_by: 'u', created_at_ms: 0, updated_at_ms: 0, updated_by: 'u',
    redaction: { kind: 'metadata_only' }, limits: defaultLimits(), raw_content_approved: false,
    ...over,
  }
}

/** A fake mirroring API typed as the real one, recording every mutation. */
function fakeApi(options: { destinations?: DestinationView[]; policies?: PolicyView[] } = {}): MirroringApi & { calls: { create: PolicyInput[]; update: { id: string; input: PolicyInput }[]; toggle: { id: string; enabled: boolean }[]; deleted: string[] } } {
  const calls = { create: [] as PolicyInput[], update: [] as { id: string; input: PolicyInput }[], toggle: [] as { id: string; enabled: boolean }[], deleted: [] as string[] }
  let policies = [...(options.policies ?? [])]
  const destinations = options.destinations ?? []
  return {
    calls,
    async getStatus() { throw new Error('not used') },
    async listDestinations() { return { destinations } },
    async createDestination() { throw new Error('not used') },
    async updateDestination() { throw new Error('not used') },
    async deleteDestination() { throw new Error('not used') },
    async listPolicies() { return { desired_revision: 1, applied_revision: 1, policies } satisfies PoliciesResponse },
    async createPolicy(input) { calls.create.push(input); const created = policy({ ...input, id: 'pol-new', desired_revision: 1 } as unknown as Partial<PolicyView>); policies.push(created); return created },
    async updatePolicy(id, input) { calls.update.push({ id, input }); return policy({ ...input, id } as unknown as Partial<PolicyView>) },
    async togglePolicy(id, enabled) { calls.toggle.push({ id, enabled }); policies = policies.map(p => p.id === id ? { ...p, enabled } : p); return policies.find(p => p.id === id)! },
    async setRawApproval() { throw new Error('not used') },
    async deletePolicy(id) { calls.deleted.push(id) },
    async history() { throw new Error('not used') },
    async getGuard() { throw new Error('not used') },
  }
}

const noMirror = { enabled: false, shared: false, destinations: [] as DestinationView[] }

describe('loadServiceMirror', () => {
  test('reports no policy and no destination honestly', async () => {
    const state = await loadServiceMirror(fakeApi(), 'svc')
    expect(state).toMatchObject({ enabled: false, shared: false, policyId: undefined, destinations: [] })
  })
  test('finds the policy of this service and marks one that covers several services as shared', async () => {
    const own = await loadServiceMirror(fakeApi({ policies: [policy()] }), 'svc')
    expect(own.policyId).toBe('pol-1')
    expect(own.enabled).toBe(false)
    const shared = await loadServiceMirror(fakeApi({ policies: [policy({ selection: { ...policy().selection, service_ids: ['svc', 'other'] } })] }), 'svc')
    expect(shared.shared).toBe(true)
  })
})

describe('applyServiceMirror', () => {
  test('mirrorEnableWithoutDestinationIsRefused', async () => {
    const api = fakeApi({ destinations: [] })
    const error = await applyServiceMirror(api, 'svc', 'Shop', true, '', noMirror)
    expect(error).toMatch(/no mirror destination/i)
    expect(api.calls.create).toEqual([])
  })

  test('enabling creates one metadata-only policy for the service', async () => {
    const api = fakeApi({ destinations: [dest] })
    const error = await applyServiceMirror(api, 'svc', 'Shop', true, 'dest-1', { ...noMirror, destinations: [dest] })
    expect(error).toBeUndefined()
    expect(api.calls.create).toHaveLength(1)
    expect(api.calls.create[0]).toMatchObject({ name: 'Shop', enabled: true, destination_id: 'dest-1', capture_level: 'metadata_only' })
    expect(api.calls.create[0]!.selection).toMatchObject({ service_ids: ['svc'] })
  })

  test('enabling an existing disabled policy toggles it on instead of creating a second one', async () => {
    const api = fakeApi({ destinations: [dest], policies: [policy()] })
    const error = await applyServiceMirror(api, 'svc', 'Shop', true, 'dest-1', { ...noMirror, policyId: 'pol-1', destinations: [dest] })
    expect(error).toBeUndefined()
    expect(api.calls.create).toEqual([])
    expect(api.calls.toggle).toEqual([{ id: 'pol-1', enabled: true }])
  })

  test('disabling toggles the policy off and never deletes it', async () => {
    const api = fakeApi({ destinations: [dest], policies: [policy({ enabled: true })] })
    const error = await applyServiceMirror(api, 'svc', 'Shop', false, '', { ...noMirror, enabled: true, policyId: 'pol-1', destinations: [dest] })
    expect(error).toBeUndefined()
    expect(api.calls.toggle).toEqual([{ id: 'pol-1', enabled: false }])
    expect(api.calls.deleted).toEqual([])
    expect(api.calls.create).toEqual([])
  })

  test('changing the destination of an existing single-service policy updates it', async () => {
    const api = fakeApi({ destinations: [dest], policies: [policy({ enabled: true })] })
    const error = await applyServiceMirror(api, 'svc', 'Shop', true, 'dest-2', { ...noMirror, enabled: true, policyId: 'pol-1', destinations: [dest] })
    expect(error).toBeUndefined()
    expect(api.calls.update).toHaveLength(1)
    expect(api.calls.update[0]!.input.destination_id).toBe('dest-2')
  })

  test('multiServicePolicyIsNeverRewritten', async () => {
    const api = fakeApi({ destinations: [dest], policies: [policy({ selection: { ...policy().selection, service_ids: ['svc', 'other'] }, enabled: true })] })
    for (const want of [true, false]) {
      const error = await applyServiceMirror(api, 'svc', 'Shop', want, want ? 'dest-1' : '', { ...noMirror, enabled: true, shared: true, policyId: 'pol-1', destinations: [dest] })
      expect(error).toMatch(/shares a mirror policy.*Mirroring page/i)
    }
    expect(api.calls.create).toEqual([])
    expect(api.calls.update).toEqual([])
    expect(api.calls.toggle).toEqual([])
  })
})

describe('serviceMirrorPolicy', () => {
  test('the policy draft is metadata-only, both directions, the default limits and only this service', () => {
    expect(serviceMirrorPolicy('svc', 'Shop', 'dest-1')).toMatchObject({
      name: 'Shop', enabled: true, destination_id: 'dest-1', capture_level: 'metadata_only',
      selection: { service_ids: ['svc'], directions: ['client_to_server', 'server_to_client'] },
      redaction: { kind: 'metadata_only' },
      limits: { queue_bytes: 1024 * 1024, retention_bytes: 256 * 1024 * 1024 },
    })
  })
})
