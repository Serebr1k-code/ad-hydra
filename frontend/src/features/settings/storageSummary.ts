/** One-line usage summary for the saved-traffic storage limit (Settings). */

/** The one usage figure both Settings views show: MiB ceiling of the additive
 * `traffic_storage_used_bytes` view field (the same accounting retention
 * evicts against). Missing or unreadable usage reads as 0, never a blank. */
export function storageUsedMib(usedBytes: number | undefined): number {
	return Math.ceil((usedBytes ?? 0) / (1024 * 1024))
}

export function storageSummary(usedBytes: number | undefined, limitMib: number): string {
	const usedMib = storageUsedMib(usedBytes)
	return `Used so far: ${usedMib} of ${limitMib} MiB. When the limit is reached, the oldest traffic is deleted first.`
}
