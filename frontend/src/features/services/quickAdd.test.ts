import { describe, expect, it } from 'bun:test'
import type { CaptureNetwork } from '@/shared/guard'
import {
  autoServiceName,
  defaultQuickChoice,
  isConcreteLocalAddress,
  isValidInterfaceName,
  quickChoices,
  quickServicePayload,
  quickSummary,
  quickTypeParts,
  serviceStatusLabel,
  validateQuickPort,
  type QuickServiceType,
} from './quickAdd'

const net = (iface: string, address: string): CaptureNetwork => ({ interface: iface, address })

describe('quickTypeParts', () => {
  it('maps the five traffic types to transport and decoder', () => {
    expect(quickTypeParts('http')).toEqual({ transport: 'tcp', protocol_id: 'http' })
    expect(quickTypeParts('text_tcp')).toEqual({ transport: 'tcp', protocol_id: 'utf8' })
    expect(quickTypeParts('text_udp')).toEqual({ transport: 'udp', protocol_id: 'utf8' })
    expect(quickTypeParts('raw_tcp')).toEqual({ transport: 'tcp', protocol_id: 'raw' })
    expect(quickTypeParts('raw_udp')).toEqual({ transport: 'udp', protocol_id: 'raw' })
  })

  it('defaults to HTTP on TCP', () => {
    expect(quickTypeParts('http')).toEqual(quickTypeParts('http' as QuickServiceType))
  })
})

describe('quickChoices', () => {
  it('offers only networks supported by Observe capture', () => {
    const choices = quickChoices([net('hlab_s', '192.0.2.1'), net('eth1', '2001:db8::10')])
    expect(choices).toEqual([
      { interface: 'hlab_s', address: '192.0.2.1' },
    ])
  })

  it('drops malformed rows instead of guessing a scope', () => {
    const choices = quickChoices([
      net('', '192.0.2.1'),
      net('eth0', ''),
      { interface: 'eth0' },
      'nope',
      null,
    ] as unknown as CaptureNetwork[])
    expect(choices).toEqual([])
  })

  it('never offers wildcard or multicast addresses', () => {
    const choices = quickChoices([
      net('eth0', '0.0.0.0'),
      net('eth0', '::'),
      net('eth0', '224.0.0.1'),
      net('eth0', 'ff02::1'),
      net('eth0', '192.0.2.7'),
    ])
    expect(choices).toEqual([{ interface: 'eth0', address: '192.0.2.7' }])
  })

  it('deduplicates repeated pairs', () => {
    const choices = quickChoices([net('eth0', '192.0.2.1'), net('eth0', '192.0.2.1')])
    expect(choices).toEqual([{ interface: 'eth0', address: '192.0.2.1' }])
  })

  it('returns an empty list for missing inventory (older Core)', () => {
    expect(quickChoices(undefined)).toEqual([])
  })
})

describe('defaultQuickChoice', () => {
  it('defaults to the single discovered choice', () => {
    const choices = [{ interface: 'hlab_s', address: '192.0.2.1' }]
    expect(defaultQuickChoice(choices)).toEqual(choices[0])
  })

  it('returns undefined when discovery found nothing', () => {
    expect(defaultQuickChoice([])).toBeUndefined()
  })

  it('requires a choice when several were discovered', () => {
    const choices = [
      { interface: 'a', address: '192.0.2.1' },
      { interface: 'b', address: '192.0.2.2' },
    ]
    expect(defaultQuickChoice(choices)).toBeUndefined()
  })
})

describe('naming and summary', () => {
  it('generates the label from the traffic type and pair', () => {
    expect(autoServiceName('http', '192.0.2.1', 24005)).toBe('HTTP · 192.0.2.1:24005')
    expect(autoServiceName('raw_tcp', '192.0.2.1', 24005)).toBe('TCP · 192.0.2.1:24005')
    expect(autoServiceName('raw_udp', '192.0.2.1', 24005)).toBe('UDP · 192.0.2.1:24005')
    expect(autoServiceName('text_tcp', '192.0.2.1', 24005)).toBe('Text TCP · 192.0.2.1:24005')
    expect(autoServiceName('text_udp', '192.0.2.1', 24005)).toBe('Text UDP · 192.0.2.1:24005')
  })

  it('summarises what will be created, independently of the name', () => {
    expect(quickSummary('http', '192.0.2.1', 24005)).toBe('HTTP · 192.0.2.1:24005')
    expect(quickSummary('raw_udp', '192.0.2.1', 53)).toBe('UDP · 192.0.2.1:53')
  })
})

describe('validateQuickPort', () => {
  it('accepts a valid port', () => {
    expect(validateQuickPort('24005')).toBe('')
    expect(validateQuickPort(' 80 ')).toBe('')
  })

  it('rejects empty, out-of-range and non-integer ports', () => {
    expect(validateQuickPort('')).toContain('port')
    expect(validateQuickPort('0')).not.toBe('')
    expect(validateQuickPort('65536')).not.toBe('')
    expect(validateQuickPort('abc')).not.toBe('')
    expect(validateQuickPort('80.5')).not.toBe('')
  })
})

describe('manual pair validation', () => {
  it('accepts concrete unicast addresses and plain interface names', () => {
    expect(isConcreteLocalAddress('192.0.2.10')).toBe(true)
    for (const address of ['2001:db8::10','127.0.0.1','169.254.1.1']) expect(isConcreteLocalAddress(address)).toBe(false)
    expect(isValidInterfaceName('*')).toBe(false)
    expect(isValidInterfaceName('hlab_s')).toBe(true)
  })

  it('never accepts a wildcard or non-address text', () => {
    expect(isConcreteLocalAddress('0.0.0.0')).toBe(false)
    expect(isConcreteLocalAddress('::')).toBe(false)
    expect(isConcreteLocalAddress('224.0.0.5')).toBe(false)
    expect(isConcreteLocalAddress('example.com')).toBe(false)
    expect(isConcreteLocalAddress('')).toBe(false)
  })

  it('rejects interface names that are not Linux interface names', () => {
    expect(isValidInterfaceName('eth 0')).toBe(false)
    expect(isValidInterfaceName('eth0/1')).toBe(false)
    expect(isValidInterfaceName('sixteen-char-name')).toBe(false)
    expect(isValidInterfaceName('')).toBe(false)
  })
})

describe('quickServicePayload', () => {
  it('builds an observe-allow enabled service with history on the exact pair', () => {
    const payload = quickServicePayload({ interface: 'hlab_s', address: '192.0.2.1' }, 24005, 'http')
    expect(payload).toEqual({
      name: 'HTTP · 192.0.2.1:24005',
      transport: 'tcp',
      protocol_id: 'http',
      enabled: true,
      retain_history: true,
      backend: {
        kind: 'guard',
        interfaces: ['hlab_s'],
        local_addresses: ['192.0.2.1'],
        service_ports: [24005],
        inspection_mode: 'observe',
        on_unavailable: 'allow',
      },
    })
  })

  it('carries the transport and decoder of the chosen type', () => {
    const payload = quickServicePayload({ interface: 'eth0', address: '192.0.2.1' }, 53, 'raw_udp')
    expect(payload.transport).toBe('udp')
    expect(payload.protocol_id).toBe('raw')
  })
})

describe('serviceStatusLabel', () => {
  it('calls a service ready only after Guard applied it', () => {
    expect(serviceStatusLabel({ enabled: true, applied_enabled: true }, undefined).text).toBe('Ready')
    expect(serviceStatusLabel({ enabled: true, applied_enabled: true }, undefined).tone).toBe('ready')
  })

  it('shows starting while the apply is still pending, never ready', () => {
    expect(serviceStatusLabel({ enabled: true, applied_enabled: null }, undefined).text).toBe('Starting…')
    expect(serviceStatusLabel({ enabled: true, applied_enabled: null }, undefined).tone).toBe('starting')
  })

  it('shows the plain off state for a disabled service', () => {
    expect(serviceStatusLabel({ enabled: false, applied_enabled: false }, undefined).text).toBe('Off')
    expect(serviceStatusLabel({ enabled: false, applied_enabled: null }, undefined).text).toBe('Off')
  })

  it('points at the reported error instead of claiming a start', () => {
    const status = serviceStatusLabel({ enabled: true, applied_enabled: null }, 'guard rejected the snapshot')
    expect(status.text).toContain('error')
    expect(status.tone).toBe('error')
    expect(status.text.toLowerCase()).not.toContain('ready')
  })
})
