import { describe, expect, test } from 'bun:test'
import { storageSummary, storageUsedMib } from './storageSummary'

describe('saved-traffic storage summary', () => {
	test('shows the current usage against the limit', () => {
		expect(storageSummary(1536 * 1024 * 1024, 1024)).toBe(
			'Used so far: 1536 of 1024 MiB. When the limit is reached, the oldest traffic is deleted first.',
		)
	})
	test('missing usage reads as zero and the limit stays visible', () => {
		expect(storageSummary(undefined, 1024)).toBe(
			'Used so far: 0 of 1024 MiB. When the limit is reached, the oldest traffic is deleted first.',
		)
		expect(storageSummary(1024, 1024)).toBe(
			'Used so far: 1 of 1024 MiB. When the limit is reached, the oldest traffic is deleted first.',
		)
	})
	// Both Settings views (the form line and the running-configuration table)
	// must compute the SAME figure from the same additive view field
	// `traffic_storage_used_bytes` — the byte count retention evicts against.
	test('the shared MiB figure is one ceiling of traffic_storage_used_bytes', () => {
		expect(storageUsedMib(undefined)).toBe(0)
		expect(storageUsedMib(0)).toBe(0)
		expect(storageUsedMib(1)).toBe(1)
		expect(storageUsedMib(1024 * 1024)).toBe(1)
		expect(storageUsedMib(1024 * 1024 + 1)).toBe(2)
		// The exact production pair: the table showed 303 of 1024 while the form
		// read a prop it never received and showed 0. Both now share one helper.
		const used = Math.round(303 * 1024 * 1024 - 37)
		expect(storageUsedMib(used)).toBe(303)
		expect(storageSummary(used, 1024)).toContain('Used so far: 303 of 1024 MiB')
	})
})
