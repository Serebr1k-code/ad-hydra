/** One-line usage summary for the saved-traffic storage limit (Settings). */
export function storageSummary(usedBytes: number | undefined, limitMib: number): string {
	const usedMib = Math.ceil((usedBytes ?? 0) / (1024 * 1024))
	return `Used so far: ${usedMib} of ${limitMib} MiB. When the limit is reached, the oldest traffic is deleted first.`
}
