/**
 * Shareable links for traffic sessions and saved filters.
 *
 * The helper only ever embeds the object's identifier in the hash route; no
 * secrets, rule source or payload bytes are ever placed in a URL. Identifiers
 * are percent-encoded so reserved characters survive a copy/paste round-trip.
 * Vue Router decodes path parameters, so readers use `route.params.id` as-is.
 *
 * The produced link is an absolute URL so it opens in a new tab or another
 * machine's browser; tests inject the origin via `base`.
 */
export function objectLink(kind: 'traffic'|'filters', id: string, base?: string): string {
 if(kind!=='traffic'&&kind!=='filters')throw new Error(`objectLink: unknown kind ${String(kind)}`)
 const origin = base ?? (typeof window === 'undefined' ? 'http://localhost' : window.location.origin)
 return new URL(`#/${kind}/${encodeURIComponent(id)}`, origin).href
}
