// Pure, offline helper for the local sample scratchpad. No execution, no
// network, no persistence: it only parses JSON text that the user pasted and
// returns diagnostics or a pretty-printed view. Content never leaves the
// component that calls it.

export const SAMPLE_LIMIT_BYTES = 64 * 1024

export type JsonAnalysis =
	| { ok: true; pretty: string }
	| { ok: false; message: string; /** character index of the error, or -1 when not applicable */ position: number; /** true when input exceeded the byte cap */ limit: boolean }

function byteLength(text: string): number {
	return new TextEncoder().encode(text).length
}

export function analyzeJson(text: string): JsonAnalysis {
	if (byteLength(text) > SAMPLE_LIMIT_BYTES) {
		return { ok: false, message: `Sample exceeds the ${SAMPLE_LIMIT_BYTES} byte (64 KiB) limit and was not analyzed.`, position: -1, limit: true }
	}
	if (text.trim().length === 0) {
		return { ok: false, message: 'No sample pasted yet.', position: -1, limit: false }
	}
	try {
		const value: unknown = JSON.parse(text)
		return { ok: true, pretty: JSON.stringify(value, null, 2) ?? '' }
	} catch (error) {
		const message = error instanceof Error ? error.message : String(error)
		const position = jsonErrorPosition(text, message)
		return { ok: false, message, position, limit: false }
	}
}

// Best-effort mapping from a JSON.parse error to a character position so the
// UI can point at the offending spot. V8 messages embed "position N".
function jsonErrorPosition(text: string, message: string): number {
	const match = /position (\d+)/i.exec(message)
	if (match) return Math.min(Number(match[1]), text.length)
	// Fallback for engines whose message has no position: point at the last
	// non-whitespace character, which is the token that broke the parse.
	for (let i = text.length - 1; i >= 0; i--) {
		if (!/\s/.test(text[i])) return i
	}
	return -1
}
