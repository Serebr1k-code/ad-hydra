/**
 * Readable formatting for the exploit version history. The API returns
 * {items:[{version,sha256,created_at,author_id}]}; artifact size and runtime
 * per version are not part of that response, so the exploit's own runtime is
 * shown next to the list instead.
 */

export interface VersionRow {
  version: string
  current: boolean
  fingerprint: string
  uploaded: number | null
}

const FINGERPRINT_CHARS = 12

export function formatVersions(payload: unknown, currentVersion: string): VersionRow[] {
  const items = payload && typeof payload === 'object' && Array.isArray((payload as { items?: unknown }).items)
    ? ((payload as { items: unknown[] }).items)
    : []
  const rows: VersionRow[] = []
  for (const item of items) {
    if (!item || typeof item !== 'object') continue
    const record = item as Record<string, unknown>
    const version = typeof record.version === 'string' && record.version ? record.version : 'unknown'
    const fingerprint = typeof record.sha256 === 'string' ? record.sha256.slice(0, FINGERPRINT_CHARS) : ''
    const uploaded = typeof record.created_at === 'number' ? record.created_at : null
    rows.push({ version, current: version === currentVersion, fingerprint, uploaded })
  }
  return rows
}

const RUNTIME_LABELS: Record<string, string> = {
  python: 'Python',
  elf: 'Binary (ELF)',
  shell: 'Bash',
}

export function runtimeLabel(runtime: string): string {
  return RUNTIME_LABELS[runtime] ?? runtime
}

export function versionSummary(
  row: VersionRow,
  runtime: string,
  formatDate: (value: unknown) => string,
): string {
  const facts = [runtimeLabel(runtime)]
  if (row.uploaded !== null) facts.push(`saved ${formatDate(row.uploaded)}`)
  if (row.fingerprint) facts.push(`fingerprint ${row.fingerprint}`)
  const head = row.current ? `${row.version} — current version` : row.version
  return `${head} · ${facts.join(' · ')}`
}
