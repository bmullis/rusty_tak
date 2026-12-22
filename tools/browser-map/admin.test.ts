import { describe, it } from "node:test"
import assert from "node:assert/strict"
import {
  AdminMessage,
  adminEffectCommands,
  adminUpdate,
  defaultAuditFilter,
  emptyAdminHealth,
  emptyAdminHistory,
  initialAdminState
} from "./admin.ts"
import type { AdminSnapshot, AdminState } from "./admin.ts"

function makeSnapshot(overrides: Partial<AdminSnapshot> = {}): AdminSnapshot {
  return {
    status: {
      ready: true,
      connectionLimit: 64,
      connections: 3,
      sessions: 2,
      accepted: 12,
      closed: 9,
      capacityRejected: 0,
      authenticationRejected: 1,
      authorizationRejected: 0,
      deliveries: 40,
      delivered: 40,
      dropped: 0,
      pending: 0,
      actor: "admin-sha256-0001",
      onboardingPackageConfigured: true,
      expiryRadar: {
        devices: { expired: 1, within24h: 1, within7d: 0, ok: 2, unknown: 0 },
        enrollments: { expired: 0, within24h: 1, within7d: 1, ok: 1 }
      },
      counts: {
        devices: { total: 4, enabled: 3, disabled: 1, admins: 1 },
        channels: { total: 2, memberships: 4 },
        enrollments: { total: 3, active: 2, disabled: 1, expired: 0 },
        missions: { configured: true, total: 1 },
        packages: { configured: false, total: 0 },
        profiles: { configured: false, total: 0 },
        plugins: { configured: false, total: 0 },
        videos: { configured: true, total: 1, active: 1 },
        history: { configured: true, total: 42, tracks: 3, retentionHours: 168 }
      }
    },
    health: emptyAdminHealth,
    sessions: [
      {
        sessionId: "sess-1",
        deviceId: "dev-1",
        deviceName: "alpha",
        callsign: "ALPHA-1",
        encoding: "tak-v1",
        connectedAt: "2026-12-20T10:00:00Z",
        lastActivityAt: "2026-12-20T10:05:00Z",
        channels: ["ops"],
        grants: [{ channel: "ops", mode: "both" }],
        isSelf: false
      }
    ],
    devices: [
      {
        id: "admin-sha256-0001",
        name: "admin",
        enabled: true,
        admin: true,
        source: "local",
        expiresAt: 1_900_000_000,
        expiryStatus: "ok",
        grants: [{ channel: "ops", mode: "both" }]
      },
      {
        id: "dev-1",
        name: "alpha",
        enabled: true,
        admin: false,
        source: "local",
        expiresAt: 1_766_200_000,
        expiryStatus: "within_24h",
        grants: [{ channel: "ops", mode: "both" }]
      },
      {
        id: "dev-2",
        name: "bravo",
        enabled: true,
        admin: false,
        source: "local",
        expiresAt: 1_700_000_000,
        expiryStatus: "expired",
        grants: []
      }
    ],
    channels: [
      {
        name: "ops",
        memberCount: 2,
        senderCount: 2,
        receiverCount: 2,
        members: [
          { id: "dev-1", name: "alpha", enabled: true, mode: "both" }
        ]
      },
      {
        name: "recon",
        memberCount: 0,
        senderCount: 0,
        receiverCount: 0,
        members: []
      }
    ],
    enrollments: [
      {
        name: "kit-01",
        uid: "KIT-01",
        expiresAt: 1_800_000_000,
        expiryStatus: "within_7d",
        enabled: true,
        expired: false,
        directory: false,
        issuedCount: 1,
        channels: ["ops"]
      }
    ],
    templates: [
      {
        name: "platoon-a",
        createdAt: 1_766_000_000,
        channels: [{ channel: "ops", access: "both" }]
      }
    ],
    missionsConfigured: true,
    missions: [],
    packagesConfigured: false,
    packages: [],
    profilesConfigured: false,
    profiles: [],
    pluginsConfigured: false,
    plugins: [],
    videosConfigured: true,
    videos: [],
    history: {
      ...emptyAdminHistory,
      configured: true,
      recordCount: 42,
      trackCount: 3,
      retentionHours: 168
    },
    audit: {
      entries: [
        {
          seq: 101,
          timestampMs: 1_766_200_000_000,
          event: "operator_access",
          outcome: "allowed",
          actor: "peer",
          identity: "admin-sha256-0001",
          session: "none"
        }
      ],
      totalBuffered: 1,
      capacity: 500
    },
    actor: "admin-sha256-0001",
    ...overrides
  }
}

function loadedState(overrides: Partial<AdminSnapshot> = {}): AdminState {
  const entered = adminUpdate(initialAdminState, AdminMessage.EnteredWorkspace())
  return adminUpdate(entered.state, AdminMessage.Loaded({ snapshot: makeSnapshot(overrides) }), {
    now: 1_766_200_100_000
  }).state
}

describe("adminUpdate MVU state transitions", () => {
  it("handles workspace entry/leave, section navigation, and tick gating", () => {
    const entered = adminUpdate(initialAdminState, AdminMessage.EnteredWorkspace())
    assert.equal(entered.state.loading, true)
    assert.deepEqual(entered.effects, [{ kind: "load-snapshot", auditFilter: defaultAuditFilter }])

    const loaded = adminUpdate(entered.state, AdminMessage.Loaded({ snapshot: makeSnapshot() }), {
      now: 1_766_200_123_000
    })
    assert.equal(loaded.state.loading, false)
    assert.equal(loaded.state.loadedAt, 1_766_200_123_000)
    assert.equal(loaded.state.devices.length, 3)
    assert.equal(loaded.state.status?.expiryRadar.devices.expired, 1)

    // Navigating to devices resets query/selection/draft/confirm/bulk and fetches snapshot
    const withNoise: AdminState = {
      ...loaded.state,
      query: "alpha",
      selectedId: "dev-1",
      bulkDeviceIds: ["dev-1"],
      error: "old error",
      errorSticky: true,
      confirm: { kind: "disable-device", id: "dev-1", label: "alpha" }
    }
    const navDevices = adminUpdate(withNoise, AdminMessage.SelectedSection({ section: "devices" }))
    assert.equal(navDevices.state.section, "devices")
    assert.equal(navDevices.state.query, "")
    assert.equal(navDevices.state.selectedId, null)
    assert.deepEqual(navDevices.state.bulkDeviceIds, [])
    assert.equal(navDevices.state.confirm, null)
    assert.equal(navDevices.state.error, "")
    assert.equal(navDevices.state.errorSticky, false)
    assert.deepEqual(navDevices.effects, [{ kind: "load-snapshot", auditFilter: defaultAuditFilter }])

    // Navigating to audit after initial load uses lightweight load-audit instead of full snapshot
    const navAudit = adminUpdate(loaded.state, AdminMessage.SelectedSection({ section: "audit" }))
    assert.equal(navAudit.state.section, "audit")
    assert.deepEqual(navAudit.effects, [{ kind: "load-audit", auditFilter: defaultAuditFilter }])

    // Tick while on audit polls load-audit; tick while busy is a no-op
    const auditTick = adminUpdate(navAudit.state, AdminMessage.Tick())
    assert.deepEqual(auditTick.effects, [{ kind: "load-audit", auditFilter: defaultAuditFilter }])

    const busyTick = adminUpdate({ ...navAudit.state, busy: "export-audit-csv" }, AdminMessage.Tick())
    assert.deepEqual(busyTick.effects, [])

    // Leaving workspace clears transient one-time secrets and confirms
    const withSecret: AdminState = {
      ...loaded.state,
      createdSecret: { name: "kit-02", uid: "KIT-02", secret: "deadbeef", expiresAt: 1_900_000_000 },
      copiedSecret: true,
      copiedHash: "abc123",
      confirm: { kind: "prune-history" }
    }
    const left = adminUpdate(withSecret, AdminMessage.LeftWorkspace())
    assert.equal(left.state.createdSecret, null)
    assert.equal(left.state.copiedSecret, false)
    assert.equal(left.state.copiedHash, null)
    assert.equal(left.state.confirm, null)
  })

  it("manages bulk device selection, bulk grant submission, and confirmed bulk disable", () => {
    const base = loadedState()

    // Toggle individual devices and select-all toggle
    const s1 = adminUpdate(base, AdminMessage.ToggledBulkDevice({ id: "dev-1" })).state
    assert.deepEqual(s1.bulkDeviceIds, ["dev-1"])

    const s2 = adminUpdate(s1, AdminMessage.ToggledBulkSelectAll({ ids: ["dev-1", "dev-2"] })).state
    assert.deepEqual(s2.bulkDeviceIds, ["dev-1", "dev-2"])

    // Submitting bulk grants defaults to the first configured channel when bulkChannel is empty
    const s3 = adminUpdate(s2, AdminMessage.ChangedBulkAccess({ access: "receive" })).state
    const grantSubmit = adminUpdate(s3, AdminMessage.SubmittedBulkGrants())
    assert.equal(grantSubmit.state.busy, "bulk-grants")
    assert.equal(grantSubmit.toast, "")
    assert.deepEqual(grantSubmit.effects, [{
      kind: "bulk-grants",
      deviceIds: ["dev-1", "dev-2"],
      channel: "ops",
      access: "receive"
    }])

    // Bulk disable requires inline confirmation before emitting bulk-status effect
    const reqDisable = adminUpdate(s2, AdminMessage.RequestedBulkDisableDevices())
    assert.deepEqual(reqDisable.state.confirm, {
      kind: "bulk-disable-devices",
      deviceIds: ["dev-1", "dev-2"]
    })
    assert.deepEqual(reqDisable.effects, [])

    const confirmed = adminUpdate(reqDisable.state, AdminMessage.ConfirmedAction())
    assert.equal(confirmed.state.busy, "bulk-status")
    assert.deepEqual(confirmed.effects, [{
      kind: "bulk-status",
      deviceIds: ["dev-1", "dev-2"],
      enabled: false
    }])

    // MutationSucceeded clears busy, confirm, bulk selection, sets toast + dismissToast, and reloads snapshot
    const done = adminUpdate(confirmed.state, AdminMessage.MutationSucceeded({ toast: "Disabled 2 devices." }))
    assert.equal(done.state.busy, null)
    assert.equal(done.state.confirm, null)
    assert.deepEqual(done.state.bulkDeviceIds, [])
    assert.equal(done.toast, "Disabled 2 devices.")
    assert.equal(done.dismissToast, true)
    assert.deepEqual(done.effects, [{ kind: "load-snapshot", auditFilter: defaultAuditFilter }])

    // Toggle select-all again when all visible are selected deselects those ids
    const deselected = adminUpdate(s2, AdminMessage.ToggledBulkSelectAll({ ids: ["dev-1", "dev-2"] })).state
    assert.deepEqual(deselected.bulkDeviceIds, [])
  })

  it("gates destructive grant removal and session disconnect behind inline confirmation", () => {
    const base = loadedState()

    // Setting mode to "none" opens remove-grant confirmation without emitting an effect yet
    const removeReq = adminUpdate(base, AdminMessage.ChangedGrant({
      channel: "ops",
      deviceId: "dev-1",
      deviceLabel: "alpha",
      mode: "none"
    }))
    assert.deepEqual(removeReq.state.confirm, {
      kind: "remove-grant",
      channel: "ops",
      deviceId: "dev-1",
      deviceLabel: "alpha"
    })
    assert.deepEqual(removeReq.effects, [])

    // Cancelling confirmation leaves state clean
    const cancelled = adminUpdate(removeReq.state, AdminMessage.CancelledConfirm())
    assert.equal(cancelled.state.confirm, null)

    // Confirming emits set-grant with mode: "none"
    const confirmedGrant = adminUpdate(removeReq.state, AdminMessage.ConfirmedAction())
    assert.equal(confirmedGrant.state.busy, "grant:ops:dev-1")
    assert.deepEqual(confirmedGrant.effects, [{
      kind: "set-grant",
      channel: "ops",
      deviceId: "dev-1",
      deviceLabel: "alpha",
      mode: "none"
    }])

    // Disconnect live session confirmation flow
    const kickReq = adminUpdate(base, AdminMessage.RequestedDisconnectSession({
      sessionId: "sess-1",
      label: "ALPHA-1 (alpha)",
      isSelf: false
    }))
    assert.equal(kickReq.state.confirm?.kind, "disconnect-session")
    const kickConfirm = adminUpdate(kickReq.state, AdminMessage.ConfirmedAction())
    assert.equal(kickConfirm.state.busy, "disconnect-session:sess-1")
    assert.deepEqual(kickConfirm.effects, [{
      kind: "disconnect-session",
      sessionId: "sess-1",
      label: "ALPHA-1 (alpha)"
    }])
  })

  it("validates batch enrollment & onboarding package drafts and handles manifest download", () => {
    const base = loadedState()

    // Batch enrollment invalid lines produce a sticky error without emitting effects
    const openBatch = adminUpdate(base, AdminMessage.OpenedDraft({
      draft: {
        kind: "batch-enrollment",
        lines: "   \n# comment only",
        ttlSeconds: 30 * 86400,
        templateName: "platoon-a"
      }
    })).state
    const invalidBatch = adminUpdate(openBatch, AdminMessage.SubmittedBatchEnrollment())
    assert.equal(invalidBatch.state.errorSticky, true)
    assert.ok(invalidBatch.state.error.length > 0)
    assert.deepEqual(invalidBatch.effects, [])

    // Valid batch enrollment lines emit batch-enrollment effect
    const validBatchDraft = adminUpdate(openBatch, AdminMessage.UpdatedBatchLines({
      value: "alpha-01\nalpha-02,ATAK-ALPHA-02"
    })).state
    const submitted = adminUpdate(validBatchDraft, AdminMessage.SubmittedBatchEnrollment())
    assert.equal(submitted.state.busy, "batch-enrollment")
    assert.deepEqual(submitted.effects, [{
      kind: "batch-enrollment",
      templateName: "platoon-a",
      grants: [
        { name: "alpha-01", ttlSeconds: 30 * 86400 },
        { name: "alpha-02", uid: "ATAK-ALPHA-02", ttlSeconds: 30 * 86400 }
      ]
    }])

    // SucceededBatchEnrollment stores one-time result and enables manifest download effect
    const batchResult = {
      templateName: "platoon-a",
      channels: [{ channel: "ops", access: "both" as const }],
      grants: [{
        name: "alpha-01",
        uid: "alpha-01",
        expiresAt: 1_800_000_000,
        expiryStatus: "ok" as const,
        enabled: true,
        expired: false,
        directory: false,
        issuedCount: 0,
        channels: ["ops"],
        secret: "0123456789abcdef"
      }]
    }
    const succeeded = adminUpdate(submitted.state, AdminMessage.SucceededBatchEnrollment({ result: batchResult }))
    assert.equal(succeeded.state.batchResult?.grants.length, 1)
    assert.equal(succeeded.toast, "Created 1 enrollment grant.")
    assert.equal(succeeded.dismissToast, true)

    const downloaded = adminUpdate(succeeded.state, AdminMessage.DownloadedBatchManifest({ format: "csv" }))
    assert.equal(downloaded.toast, "Downloaded CSV enrollment manifest.")
    assert.deepEqual(downloaded.effects, [{
      kind: "download-batch-manifest",
      result: batchResult,
      format: "csv"
    }])

    // Onboarding package validates port range 1..65535
    const pkgDraft = adminUpdate(base, AdminMessage.OpenedDraft({
      draft: {
        kind: "onboarding-package",
        name: "ops-pack",
        host: "tak.local",
        port: "70000",
        enrollmentPort: "8443"
      }
    })).state
    const badPort = adminUpdate(pkgDraft, AdminMessage.SubmittedOnboardingPackage())
    assert.equal(badPort.state.errorSticky, true)
    assert.match(badPort.state.error, /CoT port/)
    assert.deepEqual(badPort.effects, [])

    const fixedPort = adminUpdate(pkgDraft, AdminMessage.UpdatedPackageDraft({ field: "port", value: "8089" })).state
    const goodPkg = adminUpdate(fixedPort, AdminMessage.SubmittedOnboardingPackage())
    assert.equal(goodPkg.state.busy, "onboarding-package")
    assert.deepEqual(goodPkg.effects, [{
      kind: "download-onboarding-zip",
      name: "ops-pack",
      host: "tak.local",
      port: 8089,
      enrollmentPort: 8443
    }])
  })

  it("handles audit filters, audit export transitions, and fail-closed forbidden errors", () => {
    const base = loadedState()
    const onAudit = adminUpdate(base, AdminMessage.SelectedSection({ section: "audit" })).state

    // Changing audit filter triggers load-audit with updated filter
    const filtered = adminUpdate(onAudit, AdminMessage.ChangedAuditFilter({ field: "outcome", value: "forbidden" }))
    assert.equal(filtered.state.auditFilter.outcome, "forbidden")
    assert.equal(filtered.state.loading, true)
    assert.deepEqual(filtered.effects, [{
      kind: "load-audit",
      auditFilter: { ...defaultAuditFilter, outcome: "forbidden" }
    }])

    // Exporting audit records busy state and forwards current filter
    const exporting = adminUpdate(filtered.state, AdminMessage.ExportedAudit({ format: "jsonl" }))
    assert.equal(exporting.state.busy, "export-audit-jsonl")
    assert.deepEqual(exporting.effects, [{
      kind: "export-audit",
      format: "jsonl",
      auditFilter: { ...defaultAuditFilter, outcome: "forbidden" }
    }])

    // Export failure sets sticky error and clears busy; success emits toast
    const failedExport = adminUpdate(exporting.state, AdminMessage.ExportAuditDone({
      format: "jsonl",
      ok: false,
      error: "Server unavailable (503)."
    }))
    assert.equal(failedExport.state.busy, null)
    assert.equal(failedExport.state.error, "Server unavailable (503).")
    assert.equal(failedExport.state.errorSticky, true)

    // Subsequent snapshot load preserves sticky error until cleared by user action
    const afterPoll = adminUpdate(failedExport.state, AdminMessage.Loaded({ snapshot: makeSnapshot() }))
    assert.equal(afterPoll.state.error, "Server unavailable (503).")

    // Clearing filters resets filter + search + sticky error and reloads audit
    const cleared = adminUpdate(afterPoll.state, AdminMessage.ClearedAuditFilters())
    assert.deepEqual(cleared.state.auditFilter, defaultAuditFilter)
    assert.equal(cleared.state.error, "")
    assert.equal(cleared.state.errorSticky, false)
    assert.deepEqual(cleared.effects, [{ kind: "load-audit", auditFilter: defaultAuditFilter }])

    // Fail-closed: 401/403 LoadFailed revokes admin workspace and resets to initialAdminState
    const revoked = adminUpdate(base, AdminMessage.LoadFailed({ reason: "Forbidden", forbidden: true }))
    assert.equal(revoked.revokedAdmin, true)
    assert.deepEqual(revoked.state, initialAdminState)
    assert.deepEqual(revoked.effects, [])

    // Non-forbidden LoadFailed surfaces transient error without revoking admin
    const transient = adminUpdate(
      { ...base, loading: true, busy: "refreshing" },
      AdminMessage.LoadFailed({ reason: "Rusty TAK did not answer. Try again.", forbidden: false })
    )
    assert.equal(transient.revokedAdmin, undefined)
    assert.equal(transient.state.loading, false)
    assert.equal(transient.state.busy, null)
    assert.equal(transient.state.error, "Rusty TAK did not answer. Try again.")
    assert.equal(transient.state.errorSticky, false)
  })

  it("maps declarative AdminEffect values into @effect/ui Commands with switch mode preserved", () => {
    const cmds = adminEffectCommands(
      [
        { kind: "load-snapshot", auditFilter: defaultAuditFilter },
        { kind: "load-audit", auditFilter: { ...defaultAuditFilter, actor: "peer" } },
        { kind: "export-audit", format: "csv", auditFilter: defaultAuditFilter },
        { kind: "prune-history" }
      ],
      (msg) => ({ type: "wrapped" as const, msg })
    )
    assert.equal(cmds.length, 4)
    assert.equal(cmds[0]._tag, "Effect")
    assert.equal(cmds[0].name, "admin/Load")
    assert.equal(cmds[0].mode, "switch")
    assert.equal(cmds[1]._tag, "Effect")
    assert.equal(cmds[1].name, "admin/LoadAudit")
    assert.equal(cmds[1].mode, "switch")
    assert.equal(cmds[2].name, "admin/ExportAudit")
    assert.equal(cmds[3].name, "admin/PruneHistory")
  })
})
