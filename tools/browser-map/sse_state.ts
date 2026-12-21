export type ConnectionStatus = "live" | "reconnecting" | "offline" | "denied"
export type FeedTransport = "sse" | "polling"

export const SSE_BACKOFF_INITIAL_MS = 1000
export const SSE_BACKOFF_MAX_MS = 30_000

/**
 * Bounded exponential backoff for EventSource reconnection attempts.
 * attempt=0 -> 1s, 1 -> 2s, 2 -> 4s, 3 -> 8s, 4 -> 16s, >=5 -> 30s.
 */
export function sseBackoffDelayMs(attempt: number): number {
  const safeAttempt = Number.isFinite(attempt) && attempt > 0 ? Math.min(Math.floor(attempt), 10) : 0
  return Math.min(SSE_BACKOFF_MAX_MS, SSE_BACKOFF_INITIAL_MS * (2 ** safeAttempt))
}

/**
 * Human-readable Field Atlas connection indicator text.
 */
export function formatConnectionStatus(status: ConnectionStatus, transport: FeedTransport): string {
  switch (status) {
    case "live":
      return transport === "sse" ? "Live · SSE" : "Live · Polling"
    case "reconnecting":
      return "Reconnecting"
    case "denied":
      return "Access denied"
    case "offline":
      return "Offline"
  }
}
