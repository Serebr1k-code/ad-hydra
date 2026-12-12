import { describe, expect, test } from 'bun:test'
import { formatVersions, versionSummary } from './versions'

describe('versions', () => {
  test('formats the API response into a readable list with a short fingerprint', () => {
    const payload = {
      items: [
        { version: 'v1', sha256: 'a'.repeat(64), created_at: 1700000000, author_id: 'operator' },
        { version: 'v-abc', sha256: 'b'.repeat(64), created_at: 1700000900, author_id: 'operator' },
      ],
    }
    expect(formatVersions(payload, 'v1')).toEqual([
      { version: 'v1', current: true, fingerprint: 'a'.repeat(12), uploaded: 1700000000 },
      { version: 'v-abc', current: false, fingerprint: 'b'.repeat(12), uploaded: 1700000900 },
    ])
  })

  test('tolerates unexpected payloads without throwing or leaking raw JSON', () => {
    expect(formatVersions(undefined, 'v1')).toEqual([])
    expect(formatVersions({ items: 'nope' }, 'v1')).toEqual([])
    expect(formatVersions({ items: [{ sha256: 5 }, null, { version: 'v9' }] }, 'v1')).toEqual([
      { version: 'unknown', current: false, fingerprint: '', uploaded: null },
      { version: 'v9', current: false, fingerprint: '', uploaded: null },
    ])
  })

  test('versionSummary renders one human line per version fact', () => {
    const iso = (value: unknown) => (typeof value === 'number' ? new Date(value * 1000).toISOString().slice(0, 10) : 'unknown')
    expect(
      versionSummary({ version: 'v1', current: true, fingerprint: 'abc123', uploaded: 1700000000 }, 'python', iso),
    ).toBe('v1 — current version · Python · saved 2023-11-14 · fingerprint abc123')
    expect(versionSummary({ version: 'v2', current: false, fingerprint: '', uploaded: null }, 'elf', iso)).toBe(
      'v2 · Binary (ELF)',
    )
  })
})
