import { describe, expect, it } from 'bun:test'
import { parseGuardCapability, RELAY_HINT, relayListenerLines } from './guard'

describe('parseGuardCapability relay listeners', () => {
  it('narrows running and failed listeners from the GuardView relay list', () => {
    const status = parseGuardCapability({
      installed: true,
      connected: true,
      relay: [
        { service_id: 'svc-1', port: 40000, state: 'running', error_code: '', redirect_installed: false, redirect_port: 0 },
        { service_id: 'svc-2', port: 40001, state: 'failed', error_code: 'relay_bind_failed', redirect_installed: false, redirect_port: 0 },
        { service_id: '', port: 40002, state: 'running', error_code: '' },
        { service_id: 'svc-3', port: -1, state: 'running', error_code: '' },
        { service_id: 'svc-4', port: 40004, state: 'crashed', error_code: 'x' },
        'nope',
      ],
    })
    expect(status?.relay).toEqual([
      { service_id: 'svc-1', port: 40000, state: 'running', error_code: '', redirect_installed: false, redirect_port: 0 },
      { service_id: 'svc-2', port: 40001, state: 'failed', error_code: 'relay_bind_failed', redirect_installed: false, redirect_port: 0 },
    ])
  })

  it('keeps the additive redirect state when Core reports it', () => {
    const status = parseGuardCapability({
      installed: true,
      connected: true,
      relay: [
        { service_id: 'svc-1', port: 40000, state: 'running', error_code: '', redirect_installed: true, redirect_port: 21443 },
        { service_id: 'svc-2', port: 40001, state: 'failed', error_code: 'relay_bind_failed', redirect_installed: false, redirect_port: 0 },
      ],
    })
    expect(status?.relay?.[0]).toEqual({
      service_id: 'svc-1',
      port: 40000,
      state: 'running',
      error_code: '',
      redirect_installed: true,
      redirect_port: 21443,
    })
    expect(status?.relay?.[1]).toEqual({
      service_id: 'svc-2',
      port: 40001,
      state: 'failed',
      error_code: 'relay_bind_failed',
      redirect_installed: false,
      redirect_port: 0,
    })
  })

  it('leaves relay undefined when the response has no relay list', () => {
    expect(parseGuardCapability({ installed: true, connected: true })?.relay).toBeUndefined()
    expect(parseGuardCapability({ installed: true, connected: true, relay: 'nope' })?.relay).toBeUndefined()
  })
})

describe('relayListenerLines', () => {
  const names = (id: string) => (id === 'svc-1' ? 'Web' : undefined)

  it('shows running listeners plainly', () => {
    expect(
      relayListenerLines([{ service_id: 'svc-1', port: 40000, state: 'running', error_code: '', redirect_installed: false, redirect_port: 0 }], names),
    ).toEqual(['Relay — service Web, port 40000: Running'])
  })

  it('shows the redirect port when Guard reports one', () => {
    expect(
      relayListenerLines(
        [
          { service_id: 'svc-1', port: 40000, state: 'running', error_code: '', redirect_installed: true, redirect_port: 21443 },
          { service_id: 'svc-2', port: 40001, state: 'failed', error_code: 'relay_bind_failed', redirect_installed: false, redirect_port: 0 },
        ],
        names,
      ),
    ).toEqual([
      'Relay — service Web, port 40000 (redirect 21443): Running',
      'Relay — service svc-2, port 40001: Failed: Guard could not open the relay listener port on this host. (relay_bind_failed)',
    ])
  })

  it('shows failed listeners with a plain sentence and the code', () => {
    expect(
      relayListenerLines([{ service_id: 'svc-2', port: 40001, state: 'failed', error_code: 'relay_bind_failed', redirect_installed: false, redirect_port: 0 }], names),
    ).toEqual([
      'Relay — service svc-2, port 40001: Failed: Guard could not open the relay listener port on this host. (relay_bind_failed)',
    ])
  })

  it('an unknown or missing failure code still yields a readable line', () => {
    expect(
      relayListenerLines(
        [
          { service_id: 'svc-2', port: 40001, state: 'failed', error_code: 'brand_new_code', redirect_installed: false, redirect_port: 0 },
          { service_id: 'svc-3', port: 40003, state: 'failed', error_code: '', redirect_installed: false, redirect_port: 0 },
        ],
        names,
      ),
    ).toEqual([
      'Relay — service svc-2, port 40001: Failed: the relay listener reported a failure. (brand_new_code)',
      'Relay — service svc-3, port 40003: Failed.',
    ])
  })

  it('the hint explains the firewall redirect in one line', () => {
    expect(RELAY_HINT).toContain('firewall rule')
    expect(RELAY_HINT).toContain('redirect')
  })
})

describe('parseGuardCapability capture networks', () => {
  it('narrows the interface/address pairs Guard discovered', () => {
    const status = parseGuardCapability({
      installed: true,
      connected: true,
      capture_networks: [
        { interface: 'hlab_s', address: '192.0.2.1' },
        { interface: 'eth1', address: '2001:db8::10' },
      ],
    })
    expect(status?.capture_networks).toEqual([
      { interface: 'hlab_s', address: '192.0.2.1' },
      { interface: 'eth1', address: '2001:db8::10' },
    ])
  })

  it('drops malformed rows and deduplicates, never inventing a pair', () => {
    const status = parseGuardCapability({
      installed: true,
      connected: true,
      capture_networks: [
        { interface: '', address: '192.0.2.1' },
        { interface: 'eth0' },
        'nope',
        { interface: 'eth0', address: '192.0.2.1' },
        { interface: 'eth0', address: '192.0.2.1' },
      ],
    })
    expect(status?.capture_networks).toEqual([{ interface: 'eth0', address: '192.0.2.1' }])
  })

  it('leaves capture_networks undefined when Core does not report an inventory', () => {
    expect(parseGuardCapability({ installed: true, connected: true })?.capture_networks).toBeUndefined()
    expect(
      parseGuardCapability({ installed: true, connected: true, capture_networks: 'nope' })
        ?.capture_networks,
    ).toBeUndefined()
  })
})

describe('parseGuardCapability inline counters', () => {
  it('distinguishes measured eBPF drops from unavailable or missing counters', () => {
    const drops = (capture: unknown) =>
      parseGuardCapability({ installed: true, connected: true, capture })?.kernel_literal_drops
    expect(drops({ counters_available: true, kernel_literal_drops: 7 })).toBe(7)
    expect(drops({ counters_available: true, kernel_literal_drops: 0 })).toBe(0)
    expect(drops({ counters_available: false, kernel_literal_drops: 0 })).toBeUndefined()
    expect(drops({ counters_available: true })).toBeUndefined()
  })

  it('narrows the inline counter message when present', () => {
    const status = parseGuardCapability({
      installed: true,
      connected: true,
      supported_inspection_modes: ['observe', 'inline'],
      inline_counters: {
        dropped: 3,
        accepts: 10,
        scope_miss: 1,
        incomplete_allow: 0,
        incomplete_deny: 2,
        unavailable_allow: 0,
        parse_failed_allow: 0,
        admission_full: 0,
        verdict_errors: 0,
        queue_overflow: 0,
        checker_fail_allow: 4,
        checker_fail_deny: 5,
      },
    })
    expect(status?.inline_counters).toEqual({
      dropped: 3,
      accepts: 10,
      checker_fail_allow: 4,
      checker_fail_deny: 5,
      queue_overflow: 0,
    })
  })

  it('omits counters when absent or malformed, never invents zeros', () => {
    expect(parseGuardCapability({ installed: true, connected: true })?.inline_counters).toBeUndefined()
    expect(
      parseGuardCapability({ installed: true, connected: true, inline_counters: 'nope' })
        ?.inline_counters,
    ).toBeUndefined()
    expect(
      parseGuardCapability({
        installed: true,
        connected: true,
        inline_counters: { dropped: 'many', checker_fail_allow: 1 },
      })?.inline_counters,
    ).toBeUndefined()
  })
})
