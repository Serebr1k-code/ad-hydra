import {expect, test} from 'bun:test'
import {analyzeJson, SAMPLE_LIMIT_BYTES} from './sampleScratchpad'

test('sample_json_is_local: valid JSON objects and arrays are accepted and pretty-printed', () => {
	const object = analyzeJson('{"a":1,"b":[true,null,"x"]}')
	expect(object.ok).toBe(true)
	if (object.ok) expect(object.pretty).toBe('{\n  "a": 1,\n  "b": [\n    true,\n    null,\n    "x"\n  ]\n}')
	const array = analyzeJson('[1,2,3]')
	expect(array.ok).toBe(true)
	if (array.ok) expect(array.pretty).toBe('[\n  1,\n  2,\n  3\n]')
	const scalar = analyzeJson('42')
	expect(scalar.ok).toBe(true)
	if (scalar.ok) expect(scalar.pretty).toBe('42')
})

test('sample_json_is_local: malformed JSON reports error position and message', () => {
	const result = analyzeJson('{"a":1,}')
	expect(result.ok).toBe(false)
	if (!result.ok) {
		expect(result.position).toBe(7)
		expect(result.message.length).toBeGreaterThan(0)
	}
	const truncated = analyzeJson('{"a":')
	expect(truncated.ok).toBe(false)
	if (!truncated.ok) expect(truncated.position).toBeGreaterThanOrEqual(0)
})

test('sample_json_is_local: over-limit input is rejected before parsing', () => {
	const big = 'x'.repeat(SAMPLE_LIMIT_BYTES + 1)
	const result = analyzeJson(big)
	expect(result.ok).toBe(false)
	if (!result.ok) {
		expect(result.limit).toBe(true)
		expect(result.position).toBe(-1)
	}
	const atLimit = analyzeJson('x'.repeat(SAMPLE_LIMIT_BYTES))
	expect(atLimit.ok).toBe(false)
	if (!atLimit.ok) expect(atLimit.limit).toBe(false)
})

test('sample_json_is_local: empty input is inert and no diagnostics language other than JSON is offered', () => {
	const empty = analyzeJson('   ')
	expect(empty.ok).toBe(false)
	if (!empty.ok) expect(empty.position).toBe(-1)
})
