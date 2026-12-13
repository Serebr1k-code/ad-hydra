import { describe, expect, test } from 'bun:test'
import { storageSummary } from './storageSummary'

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
})
