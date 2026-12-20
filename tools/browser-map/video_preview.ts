/**
 * Pure video stream preview eligibility and health retention formatting helpers.
 * Zero external dependencies so unit tests run directly under `node --test`.
 */

const BROWSER_PREVIEW_PROTOCOLS = new Set(["http:", "https:"])

/**
 * Return true only for browser-compatible same-origin HTTP/HTTPS streams
 * without embedded credentials, matching the workspace CSP (`media-src 'self'`).
 * RTSP, RTSPS, SRT, RTMP, RTMPS, UDP, TCP, and cross-origin HTTP/HTTPS streams
 * return false so the UI presents an external-player copy cue instead of a
 * blocked `<video>` element.
 */
export function isSameOriginBrowserPlayable(rawUrl: string, pageOrigin: string): boolean {
  if (!rawUrl || !pageOrigin) return false
  let parsed: URL
  let originUrl: URL
  try {
    parsed = new URL(rawUrl)
    originUrl = new URL(pageOrigin)
  } catch {
    return false
  }
  if (!BROWSER_PREVIEW_PROTOCOLS.has(parsed.protocol)) return false
  if (parsed.origin !== originUrl.origin) return false
  if (parsed.username !== "" || parsed.password !== "") return false
  if (parsed.pathname.length <= 1) return false
  return true
}

/**
 * Format store retention/max-age policy concisely with tabular-friendly units.
 */
export function formatRetentionSummary(
  retentionHours: number | null,
  maxAgeSecs: number | null
): string {
  if (retentionHours !== null && Number.isFinite(retentionHours)) {
    if (retentionHours >= 24 && retentionHours % 24 === 0) {
      return `${retentionHours} h (${retentionHours / 24} d)`
    }
    return `${retentionHours} h`
  }
  if (maxAgeSecs !== null && Number.isFinite(maxAgeSecs)) {
    if (maxAgeSecs >= 3600 && maxAgeSecs % 3600 === 0) {
      const hours = maxAgeSecs / 3600
      return `${hours} h (${maxAgeSecs.toLocaleString("en-US")} s)`
    }
    return `${maxAgeSecs.toLocaleString("en-US")} s`
  }
  return "—"
}
