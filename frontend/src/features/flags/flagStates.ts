/**
 * Plain operator wording for flag queue states. The underlying API values are
 * kept unchanged; the labels only translate them for the Flags page.
 */

const STATE_LABELS: Record<string, string> = {
  queued: 'Waiting to send',
  inflight: 'Sending',
  accepted: 'Sent',
  failed: 'Rejected',
  retry: 'Needs review',
  quarantined: 'Needs review',
}

const STATE_OPTIONS: { value: string; label: string }[] = [
  { value: 'queued', label: 'Waiting to send' },
  { value: 'inflight', label: 'Sending' },
  { value: 'accepted', label: 'Sent' },
  { value: 'failed', label: 'Rejected' },
  { value: 'retry', label: 'Needs review (scheduled retry)' },
  { value: 'quarantined', label: 'Needs review (quarantined)' },
]

export function flagStateLabel(value: string | null | undefined): string {
  if (!value) return ''
  return STATE_LABELS[value] ?? value
}

export function flagStateOptions(): { value: string; label: string }[] {
  return [...STATE_OPTIONS]
}
