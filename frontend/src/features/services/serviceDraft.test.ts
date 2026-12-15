import { describe, expect, test } from 'bun:test'
import type { BackendInput, ServiceInput } from '@/generated/contracts'
import {
  AUTOMATIC_COLOR,
  colorPayload,
  editServicePayload,
  newServicePayload,
  pauseResumePayload,
  type ServiceDraft,
  type StoredService,
} from './serviceDraft'

const base: ServiceDraft = {
  name: '',
  interface: 'hlab_s',
  address: '192.0.2.1',
  port: 24005,
  transport: 'tcp',
  decoder: 'http',
}

const guard: Extract<BackendInput, { kind: 'guard' }> = {
  kind: 'guard',
  interfaces: ['hlab_s'],
  local_addresses: ['192.0.2.1'],
  service_ports: [24005],
  inspection_mode: 'observe',
  on_unavailable: 'allow',
}

const relaySample = { mode: 'relay', host: '10.0.0.5', port: 8080, substitute: 'never' }
const framingSample = {
  framing: { kind: 'delimiter' as const, delimiter: [13, 10] },
  max_frame: 8192,
}

function stored(over: Partial<StoredService> = {}): StoredService {
  return {
    id: 'svc-1',
    name: 'Shop',
    transport: 'tcp',
    protocol_id: 'http',
    enabled: true,
    retain_history: true,
    backend: guard,
    ...over,
  }
}

describe('newServicePayload', () => {
  test('a new service is enabled, keeps history and can block', () => {
    const payload = newServicePayload(base, undefined)
    expect(payload).toMatchObject({
      enabled: true,
      retain_history: true,
      transport: 'tcp',
      protocol_id: 'http',
      backend: { inspection_mode: 'inline', on_unavailable: 'allow' },
    })
    expect(payload.name).toBe('HTTP · 192.0.2.1:24005')
  })

  test('a typed name is kept and an optional colour is not sent as a service field', () => {
    expect(newServicePayload({ ...base, name: 'Bookshop' }, undefined).name).toBe('Bookshop')
    expect(newServicePayload({ ...base, color: '#ff0000' }, undefined)).not.toHaveProperty('color')
  })

  test('UDP with a TCP-only decoder is refused', () => {
    expect(() => newServicePayload({ ...base, transport: 'udp', decoder: 'http' }, undefined)).toThrow(/TCP only/)
  })

  test('framing parameters are sent only with a framing decoder', () => {
    expect(newServicePayload({ ...base, decoder: 'raw' }, undefined)).not.toHaveProperty('framing')
    const framed = newServicePayload(
      { ...base, transport: 'tcp', decoder: 'delimiter' },
      framingSample as never,
    )
    expect(framed.framing).toEqual(framingSample)
  })
})

describe('editServicePayload', () => {
  test('editPayloadPreservesStoredModeHistoryRelayAndFraming', () => {
    // A framed service: the delimiter decoder with its parameters.
    const source = stored({
      name: 'Shop',
      transport: 'tcp',
      protocol_id: 'delimiter',
      retain_history: false,
      backend: { ...guard, inspection_mode: 'observe' },
      relay: relaySample as never,
      framing: framingSample as never,
    })
    // A name-only edit: the network fields and the decoder equal the stored ones.
    const payload = editServicePayload({ ...base, decoder: 'delimiter', name: 'Renamed' }, source, {})
    expect(payload.retain_history).toBe(false)
    expect(payload.backend).toEqual(source.backend)
    expect(payload.relay).toEqual(relaySample)
    expect(payload.framing).toEqual(framingSample)
    expect(payload.name).toBe('Renamed')
    expect(payload).not.toHaveProperty('expected_revision')
  })

  test('the edited network fields replace the scope, and Advanced overrides only what it names', () => {
    const payload = editServicePayload(
      { ...base, interface: 'eth1', address: '192.0.2.9', port: 9000 },
      stored(),
      { retain_history: false, inspection_mode: 'observe' },
    )
    expect(payload.backend).toEqual({
      kind: 'guard',
      interfaces: ['eth1'],
      local_addresses: ['192.0.2.9'],
      service_ports: [9000],
      inspection_mode: 'observe',
      on_unavailable: 'allow',
    })
    expect(payload.retain_history).toBe(false)
  })

  test('a service with several interfaces or ports is not collapsed to one without the operator changing it', () => {
    const wide = stored({ backend: { ...guard, interfaces: ['eth0', 'eth1'], service_ports: [80, 443] } })
    const unchanged = editServicePayload({ ...base, interface: 'eth0', address: '192.0.2.1', port: 80, name: 'Shop' }, wide, {})
    expect(unchanged.backend).toEqual(wide.backend)
    // Changing the port replaces the port list; the interfaces stay as stored.
    const moved = editServicePayload({ ...base, interface: 'eth0', address: '192.0.2.1', port: 8080, name: 'Shop' }, wide, {})
    expect(moved.backend).toEqual({ ...wide.backend, service_ports: [8080] })
  })
})

describe('colour payload', () => {
  test('the Automatic choice is sent as null and a picked colour is sent in lower case', () => {
    expect(colorPayload(AUTOMATIC_COLOR)).toBeNull()
    expect(colorPayload('#FF00AA')).toBe('#ff00aa')
    // Anything that is not a colour is never sent to the service.
    expect(colorPayload('red')).toBeNull()
    expect(colorPayload('')).toBeNull()
  })
})

describe('pauseResumePayload', () => {
  test('runtime list fields are never sent to Core, which rejects unknown fields', () => {
    // What GET /services actually returns for a row: the service plus runtime metadata.
    const row = stored({ color: '#ff0000', backend_kind: 'guard', desired_revision: 4, applied_revision: 4,
      desired_enabled: true, applied_enabled: true, created_by: 'u', updated_by: 'u', hit_count: 3 } as never)
    const allowed = ['name', 'transport', 'protocol_id', 'enabled', 'retain_history', 'backend', 'framing', 'relay']
    const pausedKeys = Object.keys(pauseResumePayload(row, false))
    expect(pausedKeys.filter(k => !allowed.includes(k))).toEqual([])
    const editedKeys = Object.keys(editServicePayload({ ...base, name: 'Shop' }, row, {}))
    expect(editedKeys.filter(k => !allowed.includes(k))).toEqual([])
  })
  test('pauseResumePayloadOnlyTogglesEnabled', () => {
    const source = stored({ retain_history: false, relay: relaySample as never })
    const paused = pauseResumePayload(source, false)
    // The request body never carries the id; everything else is the stored service.
    const { id: _id, ...withoutId } = source
    void _id
    expect(paused).toEqual({ ...withoutId, name: 'Shop', enabled: false })
  })

  test('an unnamed stored service is paused under its id, because the request needs a name', () => {
    const paused = pauseResumePayload(stored({ name: undefined }), false)
    expect(paused.name).toBe('svc-1')
    expect(paused.enabled).toBe(false)
  })
})
