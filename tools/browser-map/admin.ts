import type { View } from "@effect/ui"
import type { Html } from "@effect/ui/html"
import { Schema } from "effect"

export const AdminSection = Schema.Literals(["overview", "devices", "channels", "enrollments"])
export type AdminSection = typeof AdminSection.Type

export const ChannelMode = Schema.Literals(["send", "receive", "both"])
export type ChannelMode = typeof ChannelMode.Type

export const GrantMode = Schema.Literals(["send", "receive", "both", "none"])
export type GrantMode = typeof GrantMode.Type

export const DeviceGrant = Schema.Struct({
  channel: Schema.String,
  mode: ChannelMode
})
export type DeviceGrant = typeof DeviceGrant.Type

export const AdminDevice = Schema.Struct({
  id: Schema.String,
  name: Schema.NullOr(Schema.String),
  enabled: Schema.Boolean,
  admin: Schema.Boolean,
  source: Schema.Literals(["local", "directory"]),
  grants: Schema.Array(DeviceGrant)
})
export type AdminDevice = typeof AdminDevice.Type

export const ChannelMember = Schema.Struct({
  id: Schema.String,
  name: Schema.NullOr(Schema.String),
  enabled: Schema.Boolean,
  mode: ChannelMode
})
export type ChannelMember = typeof ChannelMember.Type

export const AdminChannel = Schema.Struct({
  name: Schema.String,
  memberCount: Schema.Number,
  senderCount: Schema.Number,
  receiverCount: Schema.Number,
  members: Schema.Array(ChannelMember)
})
export type AdminChannel = typeof AdminChannel.Type

export const AdminEnrollment = Schema.Struct({
  name: Schema.String,
  uid: Schema.String,
  expiresAt: Schema.Number,
  enabled: Schema.Boolean,
  expired: Schema.Boolean,
  directory: Schema.Boolean,
  issuedCount: Schema.Number,
  channels: Schema.Array(Schema.String)
})
export type AdminEnrollment = typeof AdminEnrollment.Type

export const AdminStatus = Schema.Struct({
  ready: Schema.Boolean,
  connectionLimit: Schema.Number,
  connections: Schema.Number,
  sessions: Schema.Number,
  accepted: Schema.Number,
  closed: Schema.Number,
  capacityRejected: Schema.Number,
  authenticationRejected: Schema.Number,
  authorizationRejected: Schema.Number,
  deliveries: Schema.Number,
  delivered: Schema.Number,
  dropped: Schema.Number,
  pending: Schema.Number,
  actor: Schema.String,
  counts: Schema.Struct({
    devices: Schema.Struct({
      total: Schema.Number,
      enabled: Schema.Number,
      disabled: Schema.Number,
      admins: Schema.Number
    }),
    channels: Schema.Struct({
      total: Schema.Number,
      memberships: Schema.Number
    }),
    enrollments: Schema.Struct({
      total: Schema.Number,
      active: Schema.Number,
      disabled: Schema.Number,
      expired: Schema.Number
    })
  })
})
export type AdminStatus = typeof AdminStatus.Type

export const AdminSnapshot = Schema.Struct({
  status: AdminStatus,
  devices: Schema.Array(AdminDevice),
  channels: Schema.Array(AdminChannel),
  enrollments: Schema.Array(AdminEnrollment),
  actor: Schema.String
})
export type AdminSnapshot = typeof AdminSnapshot.Type

export const AdminDraft = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("register-device"),
    name: Schema.String,
    certificate: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("create-channel"),
    name: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("create-enrollment"),
    name: Schema.String,
    uid: Schema.String,
    ttlSeconds: Schema.Number
  })
])
export type AdminDraft = typeof AdminDraft.Type

export const AdminConfirm = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("disable-device"),
    id: Schema.String,
    label: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("remove-grant"),
    channel: Schema.String,
    deviceId: Schema.String,
    deviceLabel: Schema.String
  }),
  Schema.Struct({
    kind: Schema.Literal("disable-enrollment"),
    name: Schema.String
  })
])
export type AdminConfirm = typeof AdminConfirm.Type

export const CreatedEnrollmentSecret = Schema.Struct({
  name: Schema.String,
  uid: Schema.String,
  secret: Schema.String,
  expiresAt: Schema.Number
})
export type CreatedEnrollmentSecret = typeof CreatedEnrollmentSecret.Type

export const AdminState = Schema.Struct({
  section: AdminSection,
  loading: Schema.Boolean,
  loadedAt: Schema.NullOr(Schema.Number),
  error: Schema.String,
  errorSticky: Schema.Boolean,
  status: Schema.NullOr(AdminStatus),
  actor: Schema.String,
  devices: Schema.Array(AdminDevice),
  channels: Schema.Array(AdminChannel),
  enrollments: Schema.Array(AdminEnrollment),
  query: Schema.String,
  selectedId: Schema.NullOr(Schema.String),
  draft: Schema.NullOr(AdminDraft),
  confirm: Schema.NullOr(AdminConfirm),
  busy: Schema.NullOr(Schema.String),
  addMemberDeviceId: Schema.String,
  addMemberMode: ChannelMode,
  createdSecret: Schema.NullOr(CreatedEnrollmentSecret),
  copiedSecret: Schema.Boolean
})
export type AdminState = typeof AdminState.Type

export const initialAdminState: AdminState = {
  section: "overview",
  loading: false,
  loadedAt: null,
  error: "",
  errorSticky: false,
  status: null,
  actor: "",
  devices: [],
  channels: [],
  enrollments: [],
  query: "",
  selectedId: null,
  draft: null,
  confirm: null,
  busy: null,
  addMemberDeviceId: "",
  addMemberMode: "both",
  createdSecret: null,
  copiedSecret: false
}

export const ENROLLMENT_TTLS = [
  [3600, "1 hour"],
  [24 * 3600, "24 hours"],
  [7 * 86400, "7 days"],
  [30 * 86400, "30 days"],
  [90 * 86400, "90 days"]
] as const

const DevicesPayload = Schema.Struct({
  actor: Schema.String,
  devices: Schema.Array(AdminDevice)
})
const ChannelsPayload = Schema.Struct({
  channels: Schema.Array(AdminChannel)
})
const EnrollmentsPayload = Schema.Struct({
  enrollments: Schema.Array(AdminEnrollment)
})
const CreatedEnrollmentPayload = Schema.Struct({
  name: Schema.String,
  uid: Schema.String,
  expiresAt: Schema.Number,
  secret: Schema.String
})
const CreatedDevicePayload = Schema.Struct({
  id: Schema.String,
  name: Schema.String
})

const decodeStatus = Schema.decodeUnknownSync(AdminStatus)
const decodeDevices = Schema.decodeUnknownSync(DevicesPayload)
const decodeChannels = Schema.decodeUnknownSync(ChannelsPayload)
const decodeEnrollments = Schema.decodeUnknownSync(EnrollmentsPayload)
const decodeCreatedEnrollment = Schema.decodeUnknownSync(CreatedEnrollmentPayload)
const decodeCreatedDevice = Schema.decodeUnknownSync(CreatedDevicePayload)

export type ApiResult<T> =
  | { readonly ok: true; readonly data: T }
  | { readonly ok: false; readonly error: string; readonly status?: number }

async function readError(response: Response): Promise<string> {
  const reply = await response.json().catch(() => null) as { error?: string } | null
  return reply?.error ?? `Request failed (${response.status}).`
}

async function fetchJson(path: string, init?: RequestInit): Promise<ApiResult<unknown>> {
  try {
    const response = await fetch(path, {
      ...init,
      signal: AbortSignal.timeout(5000)
    })
    if (response.ok) {
      return { ok: true, data: await response.json() }
    }
    return { ok: false, error: await readError(response), status: response.status }
  } catch {
    return { ok: false, error: "Rusty TAK did not answer. Try again." }
  }
}

export async function fetchAdminSnapshot(): Promise<ApiResult<AdminSnapshot>> {
  const [statusRes, devicesRes, channelsRes, enrollmentsRes] = await Promise.all([
    fetchJson("/map/api/admin/status"),
    fetchJson("/map/api/admin/devices"),
    fetchJson("/map/api/admin/channels"),
    fetchJson("/map/api/admin/enrollments")
  ])
  if (!statusRes.ok) return statusRes
  if (!devicesRes.ok) return devicesRes
  if (!channelsRes.ok) return channelsRes
  if (!enrollmentsRes.ok) return enrollmentsRes
  try {
    const status = decodeStatus(statusRes.data)
    const devicesPayload = decodeDevices(devicesRes.data)
    const channelsPayload = decodeChannels(channelsRes.data)
    const enrollmentsPayload = decodeEnrollments(enrollmentsRes.data)
    return {
      ok: true,
      data: {
        status,
        devices: devicesPayload.devices,
        channels: channelsPayload.channels,
        enrollments: enrollmentsPayload.enrollments,
        actor: devicesPayload.actor || status.actor
      }
    }
  } catch {
    return { ok: false, error: "Received unexpected admin payload from Rusty TAK." }
  }
}

export async function postRegisterDevice(
  name: string,
  certificate: string
): Promise<ApiResult<{ readonly id: string; readonly name: string }>> {
  const res = await fetchJson("/map/api/admin/devices", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name, certificate })
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeCreatedDevice(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response registering local user." }
  }
}

export async function postDeviceStatus(id: string, enabled: boolean): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/devices/${encodeURIComponent(id)}/status`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ enabled })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function postCreateChannel(name: string): Promise<ApiResult<null>> {
  const res = await fetchJson("/map/api/admin/channels", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function putChannelGrant(
  channel: string,
  id: string,
  mode: GrantMode
): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/channels/${encodeURIComponent(channel)}/grants`, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id, mode })
  })
  return res.ok ? { ok: true, data: null } : res
}

export async function postCreateEnrollment(
  name: string,
  uid: string,
  ttlSeconds: number
): Promise<ApiResult<CreatedEnrollmentSecret>> {
  const payload: { name: string; ttlSeconds: number; uid?: string } = { name, ttlSeconds }
  if (uid.trim()) payload.uid = uid.trim()
  const res = await fetchJson("/map/api/admin/enrollments", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload)
  })
  if (!res.ok) return res
  try {
    return { ok: true, data: decodeCreatedEnrollment(res.data) }
  } catch {
    return { ok: false, error: "Received unexpected response creating enrollment grant." }
  }
}

export async function postDisableEnrollment(name: string): Promise<ApiResult<null>> {
  const res = await fetchJson(`/map/api/admin/enrollments/${encodeURIComponent(name)}/disable`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({})
  })
  return res.ok ? { ok: true, data: null } : res
}

export function shortFingerprint(id: string): string {
  return id.length > 16 ? `${id.slice(0, 8)}…${id.slice(-6)}` : id
}

export function deviceDisplayName(device: { readonly id: string; readonly name: string | null }): string {
  return device.name ?? shortFingerprint(device.id)
}

export function modeBadge(mode: ChannelMode): string {
  switch (mode) {
    case "both": return "IN+OUT"
    case "send": return "OUT"
    case "receive": return "IN"
  }
}

export interface AdminFormatters<M> {
  readonly timestamp: (h: Html.H<M>, seconds: number, zone?: "local" | "utc") => View.Input<M>
  readonly pendingLabel: (h: Html.H<M>, label: string) => ReadonlyArray<View.Input<M>>
}

export interface AdminActions<M> {
  readonly selectSection: (section: AdminSection) => M
  readonly refresh: () => M
  readonly search: (query: string) => M
  readonly selectItem: (id: string | null) => M
  readonly openDraft: (draft: AdminDraft) => M
  readonly cancelDraft: () => M
  readonly updateRegisterName: (value: string) => M
  readonly updateRegisterCert: (value: string) => M
  readonly submitRegisterDevice: () => M
  readonly requestDisableDevice: (id: string, label: string) => M
  readonly confirmAction: () => M
  readonly cancelConfirm: () => M
  readonly enableDevice: (id: string, label: string) => M
  readonly updateChannelName: (value: string) => M
  readonly submitCreateChannel: () => M
  readonly changeGrant: (channel: string, deviceId: string, deviceLabel: string, mode: GrantMode) => M
  readonly changeAddMemberDevice: (id: string) => M
  readonly changeAddMemberMode: (mode: ChannelMode) => M
  readonly submitAddMember: (channel: string) => M
  readonly updateEnrollmentName: (value: string) => M
  readonly updateEnrollmentUid: (value: string) => M
  readonly updateEnrollmentTtl: (seconds: number) => M
  readonly submitCreateEnrollment: () => M
  readonly copySecret: (secret: string) => M
  readonly dismissSecret: () => M
  readonly requestDisableEnrollment: (name: string) => M
}

function statusPill<M>(h: Html.H<M>, tone: "live" | "warn" | "danger" | "brand" | "neutral", label: string) {
  return h.span.class("status-pill", `pill-${tone}`).children(
    (tone === "live" || tone === "warn" || tone === "danger") && h.span.class("pill-dot").attr("aria-hidden", "true"),
    label
  )
}

function sectionHeader<M>(
  h: Html.H<M>,
  title: string,
  subtitle: string,
  primaryAction: View.Input<M>,
  refreshAction: View.Input<M>
) {
  return h.div.class("admin-section-header").children(
    h.div.class("admin-section-title").children(
      h.h1(title),
      h.p.class("admin-section-subtitle").children(subtitle)
    ),
    h.div.class("admin-header-actions").children(refreshAction, primaryAction)
  )
}

function renderOverview<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  actions: AdminActions<M>
) {
  const status = state.status
  const refreshing = state.busy === "refreshing" || (state.loading && !status)
  const totalRejected = status
    ? status.capacityRejected + status.authenticationRejected + status.authorizationRejected
    : 0

  return h.section.class("admin-main").attr("aria-label", "Server overview").children(
    sectionHeader(
      h,
      "Overview",
      status ? (status.ready ? "CoT listener accepting verified clients" : "CoT listener initializing") : "Loading live server snapshot",
      null,
      h.button.class("control", refreshing && "is-pending").disabled(refreshing)
        .attr("aria-busy", `${refreshing}`)
        .on("click", actions.refresh())
        .children(...(refreshing ? fmt.pendingLabel(h, "Refreshing…") : ["Refresh"]))
    ),
    state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
    !status
      ? h.p.class("empty").children(state.loading ? "Loading server telemetry…" : "Server status unavailable.")
      : h.div.class("admin-overview-grid").children(
        h.section.class("admin-card", "admin-readiness-card").attr("aria-label", "Readiness").children(
          h.div.class("admin-card-head").children(
            h.h2("Readiness"),
            statusPill(h, status.ready ? "live" : "warn", status.ready ? "Ready" : "Not ready")
          ),
          h.dl.class("admin-metric-row").children(
            h.div(h.dt("Active connections"), h.dd.class("metric-value").children(`${status.connections} / ${status.connectionLimit}`)),
            h.div(h.dt("Active CoT sessions"), h.dd.class("metric-value").children(String(status.sessions))),
            h.div(h.dt("Pending deliveries"), h.dd.class("metric-value").children(String(status.pending)))
          )
        ),
        h.section.class("admin-card").attr("aria-label", "Connections and relay traffic").children(
          h.h2("Traffic counters"),
          h.dl.class("admin-stat-grid").children(
            h.div(h.dt("Accepted"), h.dd.class("metric-value").children(String(status.accepted))),
            h.div(h.dt("Closed"), h.dd.class("metric-value").children(String(status.closed))),
            h.div(h.dt("Delivered"), h.dd.class("metric-value").children(String(status.delivered))),
            h.div(h.dt("Dropped"), h.dd.class("metric-value", status.dropped > 0 && "metric-warn").children(String(status.dropped))),
            h.div(h.dt("Rejected (total)"), h.dd.class("metric-value", totalRejected > 0 && "metric-warn").children(String(totalRejected))),
            h.div(h.dt("Auth / Authz / Cap"), h.dd.class("metric-value", "metric-small").children(
              `${status.authenticationRejected} / ${status.authorizationRejected} / ${status.capacityRejected}`
            ))
          )
        ),
        h.section.class("admin-card").attr("aria-label", "Policy inventory").children(
          h.h2("Policy inventory"),
          h.div.class("admin-inventory-grid").children(
            h.button.class("inventory-tile").on("click", actions.selectSection("devices")).children(
              h.span.class("inventory-label").children("Devices"),
              h.strong.class("metric-value").children(String(status.counts.devices.total)),
              h.small(`${status.counts.devices.enabled} enabled · ${status.counts.devices.disabled} disabled · ${status.counts.devices.admins} admin`)
            ),
            h.button.class("inventory-tile").on("click", actions.selectSection("channels")).children(
              h.span.class("inventory-label").children("Channels"),
              h.strong.class("metric-value").children(String(status.counts.channels.total)),
              h.small(`${status.counts.channels.memberships} channel grants`)
            ),
            h.button.class("inventory-tile").on("click", actions.selectSection("enrollments")).children(
              h.span.class("inventory-label").children("Enrollment grants"),
              h.strong.class("metric-value").children(String(status.counts.enrollments.total)),
              h.small(`${status.counts.enrollments.active} active · ${status.counts.enrollments.disabled} disabled · ${status.counts.enrollments.expired} expired`)
            )
          )
        )
      )
  )
}

function renderDeviceInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  actions: AdminActions<M>
) {
  if (state.draft?.kind === "register-device") {
    const draft = state.draft
    const pending = state.busy === "register-device"
    const canSubmit = !pending && draft.name.trim().length > 0 && draft.certificate.includes("BEGIN CERTIFICATE")
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Register local user")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Register local user"),
        h.button.class("control", "quiet").disabled(pending).on("click", actions.cancelDraft()).children("Close")
      ),
      h.label.children(
        "User name",
        h.input.class("field").attr("type", "text").attr("maxlength", "64")
          .attr("placeholder", "e.g. dispatch-east")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => actions.updateRegisterName(value))
      ),
      h.label.children(
        "Client certificate (PEM)",
        h.textarea.class("field", "pem-field").attr("rows", "8")
          .attr("placeholder", "-----BEGIN CERTIFICATE-----\n...")
          .value(draft.certificate).disabled(pending)
          .on("input", ({ value }) => actions.updateRegisterCert(value))
      ),
      h.p.class("admin-hint").children("New local users are created with standard access. Admin roles are managed only via the local CLI."),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", actions.submitRegisterDevice())
          .children(...(pending ? fmt.pendingLabel(h, "Registering…") : ["Register user"])),
        h.button.class("control").disabled(pending).on("click", actions.cancelDraft()).children("Cancel")
      )
    )
  }

  const device = state.selectedId ? state.devices.find((d) => d.id === state.selectedId) : null
  if (!device) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Device inspector").children(
      h.p.class("empty").children("Select a device to inspect its fingerprint, channel grants, and access status.")
    )
  }

  const label = deviceDisplayName(device)
  const isSelf = device.id === state.actor
  const statusBusy = state.busy === `device-status:${device.id}`
  const confirmingDisable = state.confirm?.kind === "disable-device" && state.confirm.id === device.id
  const grantMap = new Map(device.grants.map((g) => [g.channel, g.mode]))

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Device ${label}`).children(
    h.div.class("inspector-heading").children(
      h.h2(label),
      h.button.class("control", "quiet").on("click", actions.selectItem(null)).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, device.enabled ? "live" : "danger", device.enabled ? "Enabled" : "Disabled"),
      device.admin && statusPill(h, "brand", "Admin"),
      isSelf && statusPill(h, "neutral", "Current session"),
      device.source === "directory" && statusPill(h, "neutral", "Directory")
    ),
    h.dl.class("inspector-facts").children(
      h.div.class("time-fact").children(
        h.dt("SHA-256 fingerprint"),
        h.dd.class("coordinates", "fingerprint-full").children(device.id)
      ),
      h.div(h.dt("Name"), h.dd(device.name ?? "Unnamed certificate")),
      h.div(h.dt("Role"), h.dd(device.admin ? "Administrator (CLI-managed)" : "Standard device")),
      h.div(h.dt("Source"), h.dd(device.source === "directory" ? "Directory enrolled" : "Local store"))
    ),
    h.div.class("admin-subsection").children(
      h.h3("Channel grants"),
      device.source === "directory"
        ? h.p.class("admin-hint").children("Channel membership is managed by directory enrollment.")
        : state.channels.length === 0
          ? h.p.class("empty").children("No channels configured yet.")
          : h.div.class("grant-editor-list").children(
            !device.enabled && h.p.class("admin-hint").children("Enable this device to grant channel access. Existing grants can still be removed."),
            ...state.channels.map((ch) => {
              const currentMode: GrantMode = grantMap.get(ch.name) ?? "none"
              const grantBusy = state.busy === `grant:${ch.name}:${device.id}`
              const confirmingRemove = state.confirm?.kind === "remove-grant"
                && state.confirm.channel === ch.name
                && state.confirm.deviceId === device.id
              return h.div.class("grant-editor-row").children(
                h.div.class("grant-editor-main").children(
                  h.span.class("grant-channel-name").children(ch.name),
                  h.select.class("field", "grant-select")
                    .attr("aria-label", `${ch.name} grant for ${label}`)
                    .disabled(state.busy !== null || (!device.enabled && currentMode === "none"))
                    .on("change", ({ value }) => actions.changeGrant(ch.name, device.id, label, value as GrantMode))
                    .children(
                      h.option.attr("value", "none").selected(currentMode === "none").children("None"),
                      h.option.attr("value", "receive").selected(currentMode === "receive").disabled(!device.enabled).children("IN (Receive)"),
                      h.option.attr("value", "send").selected(currentMode === "send").disabled(!device.enabled).children("OUT (Send)"),
                      h.option.attr("value", "both").selected(currentMode === "both").disabled(!device.enabled).children("IN+OUT (Both)")
                    )
                ),
                grantBusy && h.p.class("admin-busy-note").children(...fmt.pendingLabel(h, "Updating grant…")),
                confirmingRemove && h.div.class("inspector-confirm").children(
                  h.p(`Remove ${label} from ${ch.name}?`),
                  h.div.class("inspector-actions").children(
                    h.button.class("control", "danger", grantBusy && "is-pending")
                      .disabled(state.busy !== null).attr("aria-busy", `${grantBusy}`)
                      .on("click", actions.confirmAction())
                      .children(...(grantBusy ? fmt.pendingLabel(h, "Removing…") : ["Remove access"])),
                    h.button.class("control").disabled(grantBusy).on("click", actions.cancelConfirm()).children("Cancel")
                  )
                )
              )
            })
          )
    ),
    h.div.class("admin-subsection").children(
      h.h3("Access"),
      isSelf
        ? h.p.class("admin-hint").children("Your current admin certificate cannot be disabled from this session.")
        : device.enabled
          ? (confirmingDisable
            ? h.div.class("inspector-confirm").children(
              h.p(`Disable ${label}? Active CoT and map sessions for this certificate will be closed immediately.`),
              h.div.class("inspector-actions").children(
                h.button.class("control", "danger", statusBusy && "is-pending")
                  .disabled(state.busy !== null).attr("aria-busy", `${statusBusy}`)
                  .attr("aria-label", statusBusy ? `Disabling ${label}` : `Confirm disable ${label}`)
                  .on("click", actions.confirmAction())
                  .children(...(statusBusy ? fmt.pendingLabel(h, "Disabling…") : ["Disable device"])),
                h.button.class("control").disabled(statusBusy).on("click", actions.cancelConfirm()).children("Cancel")
              )
            )
            : h.button.class("control", "danger").disabled(state.busy !== null)
              .attr("aria-label", `Disable ${label}`)
              .on("click", actions.requestDisableDevice(device.id, label))
              .children("Disable device"))
          : h.button.class("control", "primary", statusBusy && "is-pending")
            .disabled(state.busy !== null).attr("aria-busy", `${statusBusy}`)
            .attr("aria-label", statusBusy ? `Enabling ${label}` : `Enable ${label}`)
            .on("click", actions.enableDevice(device.id, label))
            .children(...(statusBusy ? fmt.pendingLabel(h, "Enabling…") : ["Enable device"]))
    )
  )
}

function renderChannelInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  actions: AdminActions<M>
) {
  if (state.draft?.kind === "create-channel") {
    const draft = state.draft
    const pending = state.busy === "create-channel"
    const canSubmit = !pending && draft.name.trim().length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Create channel")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Create channel"),
        h.button.class("control", "quiet").disabled(pending).on("click", actions.cancelDraft()).children("Close")
      ),
      h.label.children(
        "Channel name",
        h.input.class("field").attr("type", "text").attr("maxlength", "64")
          .attr("placeholder", "e.g. ops-north")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => actions.updateChannelName(value))
      ),
      h.p.class("admin-hint").children("1–64 ASCII letters, digits, dots, underscores, or hyphens."),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", actions.submitCreateChannel())
          .children(...(pending ? fmt.pendingLabel(h, "Creating…") : ["Create channel"])),
        h.button.class("control").disabled(pending).on("click", actions.cancelDraft()).children("Cancel")
      )
    )
  }

  const channel = state.selectedId ? state.channels.find((c) => c.name === state.selectedId) : null
  if (!channel) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Channel inspector").children(
      h.p.class("empty").children("Select a channel to inspect authorized members or add a device.")
    )
  }

  const memberIds = new Set(channel.members.map((m) => m.id))
  const candidates = state.devices.filter((d) => d.enabled && d.source === "local" && !memberIds.has(d.id))
  const addBusy = state.busy === `grant:${channel.name}:${state.addMemberDeviceId}`

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Channel ${channel.name}`).children(
    h.div.class("inspector-heading").children(
      h.h2(channel.name),
      h.button.class("control", "quiet").on("click", actions.selectItem(null)).children("Close")
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Members"), h.dd.class("coordinates").children(String(channel.memberCount))),
      h.div(h.dt("Senders (OUT)"), h.dd.class("coordinates").children(String(channel.senderCount))),
      h.div(h.dt("Receivers (IN)"), h.dd.class("coordinates").children(String(channel.receiverCount)))
    ),
    h.div.class("admin-subsection").children(
      h.h3("Authorized members"),
      channel.members.length === 0
        ? h.p.class("empty").children("No devices granted access to this channel yet.")
        : h.div.class("grant-editor-list").children(
          ...channel.members.map((member) => {
            const label = deviceDisplayName(member)
            const fullDevice = state.devices.find((d) => d.id === member.id)
            const isDirectory = fullDevice?.source === "directory"
            const grantBusy = state.busy === `grant:${channel.name}:${member.id}`
            const confirmingRemove = state.confirm?.kind === "remove-grant"
              && state.confirm.channel === channel.name
              && state.confirm.deviceId === member.id
            return h.div.class("grant-editor-row").children(
              h.div.class("grant-editor-main").children(
                h.div.class("grant-member-info").children(
                  h.strong(label),
                  h.small.class("coordinates").children(shortFingerprint(member.id))
                ),
                h.select.class("field", "grant-select")
                  .attr("aria-label", `Mode for ${label} on ${channel.name}`)
                  .disabled(state.busy !== null || isDirectory)
                  .on("change", ({ value }) => actions.changeGrant(channel.name, member.id, label, value as GrantMode))
                  .children(
                    h.option.attr("value", "none").selected(false).children("None (Remove)"),
                    h.option.attr("value", "receive").selected(member.mode === "receive").disabled(!member.enabled).children("IN (Receive)"),
                    h.option.attr("value", "send").selected(member.mode === "send").disabled(!member.enabled).children("OUT (Send)"),
                    h.option.attr("value", "both").selected(member.mode === "both").disabled(!member.enabled).children("IN+OUT (Both)")
                  )
              ),
              grantBusy && h.p.class("admin-busy-note").children(...fmt.pendingLabel(h, "Updating grant…")),
              confirmingRemove && h.div.class("inspector-confirm").children(
                h.p(`Remove ${label} from ${channel.name}?`),
                h.div.class("inspector-actions").children(
                  h.button.class("control", "danger", grantBusy && "is-pending")
                    .disabled(state.busy !== null).attr("aria-busy", `${grantBusy}`)
                    .on("click", actions.confirmAction())
                    .children(...(grantBusy ? fmt.pendingLabel(h, "Removing…") : ["Remove access"])),
                  h.button.class("control").disabled(grantBusy).on("click", actions.cancelConfirm()).children("Cancel")
                )
              )
            )
          })
        )
    ),
    h.div.class("admin-subsection").children(
      h.h3("Add device to channel"),
      candidates.length === 0
        ? h.p.class("admin-hint").children("All enabled local devices already have access to this channel.")
        : h.div.class("add-member-form").children(
          h.label.children(
            "Device",
            h.select.class("field").disabled(state.busy !== null)
              .on("change", ({ value }) => actions.changeAddMemberDevice(value))
              .children(
                h.option.attr("value", "").selected(!state.addMemberDeviceId).children("Select an enabled device"),
                ...candidates.map((d) => h.option.attr("value", d.id).selected(state.addMemberDeviceId === d.id)
                  .children(d.name ? `${d.name} (${shortFingerprint(d.id)})` : shortFingerprint(d.id)))
              )
          ),
          h.label.children(
            "Access mode",
            h.select.class("field").disabled(state.busy !== null)
              .on("change", ({ value }) => actions.changeAddMemberMode(value as ChannelMode))
              .children(
                h.option.attr("value", "both").selected(state.addMemberMode === "both").children("IN+OUT (Both)"),
                h.option.attr("value", "receive").selected(state.addMemberMode === "receive").children("IN (Receive)"),
                h.option.attr("value", "send").selected(state.addMemberMode === "send").children("OUT (Send)")
              )
          ),
          h.button.class("control", "primary", addBusy && "is-pending")
            .disabled(state.busy !== null || !state.addMemberDeviceId)
            .attr("aria-busy", `${addBusy}`)
            .on("click", actions.submitAddMember(channel.name))
            .children(...(addBusy ? fmt.pendingLabel(h, "Granting…") : ["Grant access"]))
        )
    )
  )
}

function renderEnrollmentInspector<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  actions: AdminActions<M>
) {
  if (state.createdSecret) {
    const secret = state.createdSecret
    return h.section.class("inspector", "admin-inspector", "secret-reveal").attr("aria-label", "One-time enrollment secret").children(
      h.div.class("inspector-heading").children(
        h.h2("One-time enrollment secret"),
        h.button.class("control", "quiet").on("click", actions.dismissSecret()).children("Done")
      ),
      h.p.class("secret-warning").children(
        "Copy this secret now. Rusty TAK stores only a hash and will not show it again after you close this panel."
      ),
      h.dl.class("inspector-facts").children(
        h.div(h.dt("Grant name"), h.dd(secret.name)),
        h.div(h.dt("Client UID"), h.dd.class("coordinates").children(secret.uid)),
        h.div.class("time-fact").children(h.dt("Expires"), h.dd(fmt.timestamp(h, secret.expiresAt), h.small(fmt.timestamp(h, secret.expiresAt, "utc"))))
      ),
      h.div.class("secret-box").children(
        h.code.class("coordinates", "secret-value").children(secret.secret)
      ),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary").on("click", actions.copySecret(secret.secret))
          .children(state.copiedSecret ? "Copied secret" : "Copy secret"),
        h.button.class("control").on("click", actions.dismissSecret()).children("Done")
      )
    )
  }

  if (state.draft?.kind === "create-enrollment") {
    const draft = state.draft
    const pending = state.busy === "create-enrollment"
    const canSubmit = !pending && draft.name.trim().length > 0
    return h.section.class("inspector", "admin-inspector").attr("aria-label", "Create enrollment grant")
      .attr("aria-busy", `${pending}`).children(
      h.div.class("inspector-heading").children(
        h.h2("Create enrollment grant"),
        h.button.class("control", "quiet").disabled(pending).on("click", actions.cancelDraft()).children("Close")
      ),
      h.label.children(
        "Grant name",
        h.input.class("field").attr("type", "text").attr("maxlength", "128")
          .attr("placeholder", "e.g. field-kit-01")
          .value(draft.name).disabled(pending)
          .on("input", ({ value }) => actions.updateEnrollmentName(value))
      ),
      h.label.children(
        "Client UID (optional)",
        h.input.class("field").attr("type", "text").attr("maxlength", "128")
          .attr("placeholder", "Defaults to grant name")
          .value(draft.uid).disabled(pending)
          .on("input", ({ value }) => actions.updateEnrollmentUid(value))
      ),
      h.label.children(
        "Expires after",
        h.select.class("field").disabled(pending)
          .on("change", ({ value }) => actions.updateEnrollmentTtl(Number(value)))
          .children(
            ...ENROLLMENT_TTLS.map(([seconds, label]) =>
              h.option.attr("value", String(seconds)).selected(draft.ttlSeconds === seconds).children(label))
          )
      ),
      h.p.class("admin-hint").children("Rusty TAK generates a 256-bit one-time secret shown once on creation. Enrollment grants never confer admin privileges."),
      h.div.class("inspector-actions").children(
        h.button.class("control", "primary", pending && "is-pending")
          .disabled(!canSubmit).attr("aria-busy", `${pending}`)
          .on("click", actions.submitCreateEnrollment())
          .children(...(pending ? fmt.pendingLabel(h, "Creating…") : ["Create grant"])),
        h.button.class("control").disabled(pending).on("click", actions.cancelDraft()).children("Cancel")
      )
    )
  }

  const grant = state.selectedId ? state.enrollments.find((e) => e.name === state.selectedId) : null
  if (!grant) {
    return h.section.class("admin-inspector-empty").attr("aria-label", "Enrollment inspector").children(
      h.p.class("empty").children("Select an enrollment grant to inspect its status or create a new grant.")
    )
  }

  const busy = state.busy === `disable-enrollment:${grant.name}`
  const confirming = state.confirm?.kind === "disable-enrollment" && state.confirm.name === grant.name
  const tone = !grant.enabled ? "danger" : grant.expired ? "warn" : "live"
  const stateLabel = !grant.enabled ? "Disabled" : grant.expired ? "Expired" : "Active"

  return h.section.class("inspector", "admin-inspector").attr("aria-label", `Enrollment grant ${grant.name}`).children(
    h.div.class("inspector-heading").children(
      h.h2(grant.name),
      h.button.class("control", "quiet").on("click", actions.selectItem(null)).children("Close")
    ),
    h.div.class("pill-row").children(
      statusPill(h, tone, stateLabel),
      grant.directory && statusPill(h, "neutral", "Directory")
    ),
    h.dl.class("inspector-facts").children(
      h.div(h.dt("Client UID"), h.dd.class("coordinates").children(grant.uid)),
      h.div(h.dt("Type"), h.dd(grant.directory ? "Directory scope" : "Local secret")),
      h.div(h.dt("Issued certs"), h.dd.class("coordinates").children(String(grant.issuedCount))),
      h.div(h.dt("Channels"), h.dd(grant.channels.length ? grant.channels.join(", ") : "None yet")),
      h.div.class("time-fact").children(h.dt("Expires"), h.dd(fmt.timestamp(h, grant.expiresAt), h.small(fmt.timestamp(h, grant.expiresAt, "utc"))))
    ),
    grant.enabled && (confirming
      ? h.div.class("inspector-confirm").children(
        h.p(`Disable enrollment grant ${grant.name}? No new certificates can be issued and any devices enrolled under this grant will be disabled.`),
        h.div.class("inspector-actions").children(
          h.button.class("control", "danger", busy && "is-pending")
            .disabled(state.busy !== null).attr("aria-busy", `${busy}`)
            .attr("aria-label", busy ? `Disabling ${grant.name}` : `Confirm disable ${grant.name}`)
            .on("click", actions.confirmAction())
            .children(...(busy ? fmt.pendingLabel(h, "Disabling…") : ["Disable grant"])),
          h.button.class("control").disabled(busy).on("click", actions.cancelConfirm()).children("Cancel")
        )
      )
      : h.button.class("control", "danger").disabled(state.busy !== null)
        .attr("aria-label", `Disable enrollment grant ${grant.name}`)
        .on("click", actions.requestDisableEnrollment(grant.name))
        .children("Disable grant"))
  )
}

export function renderAdminWorkspace<M>(
  h: Html.H<M>,
  state: AdminState,
  fmt: AdminFormatters<M>,
  actions: AdminActions<M>
) {
  const q = state.query.trim().toLowerCase()
  const filteredDevices = state.devices.filter((d) =>
    !q || d.id.toLowerCase().includes(q) || (d.name?.toLowerCase().includes(q) ?? false)
      || d.grants.some((g) => g.channel.toLowerCase().includes(q))
  )
  const filteredChannels = state.channels.filter((c) => !q || c.name.toLowerCase().includes(q))
  const filteredEnrollments = state.enrollments.filter((e) =>
    !q || e.name.toLowerCase().includes(q) || e.uid.toLowerCase().includes(q)
  )

  const navItems: ReadonlyArray<{ readonly id: AdminSection; readonly label: string; readonly count?: number }> = [
    { id: "overview", label: "Overview" },
    { id: "devices", label: "Devices", count: state.devices.length },
    { id: "channels", label: "Channels", count: state.channels.length },
    { id: "enrollments", label: "Enrollment", count: state.enrollments.length }
  ]

  const hasInspector = state.section !== "overview"
  const inspectorOpen = hasInspector && (state.selectedId !== null || state.draft !== null || state.createdSecret !== null)

  let mainContent: View.Input<M>
  let inspectorContent: View.Input<M> = null

  if (state.section === "overview") {
    mainContent = renderOverview(h, state, fmt, actions)
  } else if (state.section === "devices") {
    inspectorContent = renderDeviceInspector(h, state, fmt, actions)
    mainContent = h.section.class("admin-main").attr("aria-label", "Devices").children(
      sectionHeader(
        h,
        "Devices",
        "Authorized client certificates, admin roles, and channel access",
        h.button.class("control", "primary").disabled(state.busy !== null)
          .on("click", actions.openDraft({ kind: "register-device", name: "", certificate: "" }))
          .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Register local user"),
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", actions.refresh()).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.div.class("admin-search").children(
        h.input.class("field").attr("type", "search")
          .attr("placeholder", "Search devices by name, fingerprint, or channel")
          .attr("aria-label", "Search devices")
          .value(state.query)
          .on("input", ({ value }) => actions.search(value))
      ),
      h.div.class("item-list", "admin-list").children(
        filteredDevices.length === 0
          ? h.p.class("empty").children(state.devices.length ? "No matching devices" : "No devices registered")
          : null,
        ...filteredDevices.map((device) => {
          const isSelf = device.id === state.actor
          const channelSummary = device.grants.length
            ? device.grants.map((g) => `${g.channel} (${modeBadge(g.mode)})`).join(" · ")
            : "No channels"
          return h.button.class("item-row", "admin-row")
            .attr("aria-pressed", `${state.selectedId === device.id && state.draft === null}`)
            .on("click", actions.selectItem(device.id))
            .children(
              h.span.class("admin-row-main").children(
                h.span.class("admin-row-title").children(
                  h.strong(deviceDisplayName(device)),
                  device.name && h.span.class("coordinates", "row-fingerprint").children(shortFingerprint(device.id))
                ),
                h.small(channelSummary)
              ),
              h.span.class("admin-row-pills").children(
                statusPill(h, device.enabled ? "live" : "danger", device.enabled ? "Enabled" : "Disabled"),
                device.admin && statusPill(h, "brand", "Admin"),
                isSelf && statusPill(h, "neutral", "You")
              )
            )
        })
      )
    )
  } else if (state.section === "channels") {
    inspectorContent = renderChannelInspector(h, state, fmt, actions)
    mainContent = h.section.class("admin-main").attr("aria-label", "Channels").children(
      sectionHeader(
        h,
        "Channels",
        "Directional CoT and map routing groups",
        h.button.class("control", "primary").disabled(state.busy !== null)
          .on("click", actions.openDraft({ kind: "create-channel", name: "" }))
          .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Create channel"),
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", actions.refresh()).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.div.class("admin-search").children(
        h.input.class("field").attr("type", "search")
          .attr("placeholder", "Search channels")
          .attr("aria-label", "Search channels")
          .value(state.query)
          .on("input", ({ value }) => actions.search(value))
      ),
      h.div.class("item-list", "admin-list").children(
        filteredChannels.length === 0
          ? h.p.class("empty").children(state.channels.length ? "No matching channels" : "No channels configured")
          : null,
        ...filteredChannels.map((channel) =>
          h.button.class("item-row", "admin-row")
            .attr("aria-pressed", `${state.selectedId === channel.name && state.draft === null}`)
            .on("click", actions.selectItem(channel.name))
            .children(
              h.span.class("admin-row-main").children(
                h.strong(channel.name),
                h.small.class("tabular-summary").children(
                  `${channel.senderCount} senders · ${channel.receiverCount} receivers`
                )
              ),
              h.span.class("panel-count").children(`${channel.memberCount} ${channel.memberCount === 1 ? "member" : "members"}`)
            )
        )
      )
    )
  } else {
    inspectorContent = renderEnrollmentInspector(h, state, fmt, actions)
    mainContent = h.section.class("admin-main").attr("aria-label", "Enrollment grants").children(
      sectionHeader(
        h,
        "Enrollment",
        "Scoped client certificate issuance grants",
        h.button.class("control", "primary").disabled(state.busy !== null)
          .on("click", actions.openDraft({ kind: "create-enrollment", name: "", uid: "", ttlSeconds: 90 * 86400 }))
          .children(h.span.class("control-symbol").attr("aria-hidden", "true").children("+"), "Create enrollment grant"),
        h.button.class("control", "quiet").disabled(state.busy !== null)
          .on("click", actions.refresh()).children("Refresh")
      ),
      state.error && h.p.class("action-error").attr("role", "alert").children(state.error),
      h.div.class("admin-search").children(
        h.input.class("field").attr("type", "search")
          .attr("placeholder", "Search enrollment grants by name or UID")
          .attr("aria-label", "Search enrollment grants")
          .value(state.query)
          .on("input", ({ value }) => actions.search(value))
      ),
      h.div.class("item-list", "admin-list").children(
        filteredEnrollments.length === 0
          ? h.p.class("empty").children(state.enrollments.length ? "No matching enrollment grants" : "No enrollment grants created")
          : null,
        ...filteredEnrollments.map((grant) => {
          const tone = !grant.enabled ? "danger" : grant.expired ? "warn" : "live"
          const statusLabel = !grant.enabled ? "Disabled" : grant.expired ? "Expired" : "Active"
          return h.button.class("item-row", "admin-row")
            .attr("aria-pressed", `${state.selectedId === grant.name && state.draft === null && state.createdSecret === null}`)
            .on("click", actions.selectItem(grant.name))
            .children(
              h.span.class("admin-row-main").children(
                h.span.class("admin-row-title").children(
                  h.strong(grant.name),
                  h.span.class("coordinates", "row-fingerprint").children(grant.uid)
                ),
                h.small("Expires ", fmt.timestamp(h, grant.expiresAt), ` · ${grant.issuedCount} issued`)
              ),
              h.span.class("admin-row-pills").children(
                statusPill(h, tone, statusLabel),
                grant.directory && statusPill(h, "neutral", "Directory")
              )
            )
        })
      )
    )
  }

  return h.div.class("admin-workspace", !hasInspector && "no-inspector", inspectorOpen && "inspector-open").children(
    h.nav.class("admin-nav").attr("aria-label", "Admin sections").children(
      ...navItems.map((item) =>
        h.button.class("admin-nav-item")
          .attr("aria-current", state.section === item.id ? "page" : "false")
          .on("click", actions.selectSection(item.id))
          .children(
            h.span(item.label),
            item.count !== undefined && h.span.class("panel-count").attr("aria-hidden", "true").children(String(item.count))
          )
      )
    ),
    h.div.class("admin-body").children(
      mainContent,
      hasInspector && h.aside.class("admin-inspector-rail").attr("aria-label", "Inspector").children(inspectorContent)
    )
  )
}
