# Working in Rusty TAK

Ask one question at a time, including during grilling sessions. Present clickable options, mark the recommended choice and briefly explain it. Wait for the user's answer before asking the next question.

Use the [backlog](docs/backlog.md) as the local issue tracker. When completing a task, update its checkbox and link its result in the same change. Add new tasks with an observable completion criterion.

## QA before PRs and merges

During code review, the `antigravity` review agent must derive and emit a concrete **On-Device QA Checklist** from the diff covering both new functionality and regression checkpoints (including fresh-from-zero onboarding/connection and touched workflows).

After the review agent approves a worktree's changes, run **on-device QA on a real connected Android device** before opening or merging PRs targeting `main`. Execute the flow **fresh from zero**: start a fresh Rusty TAK server, complete fresh ATAK onboarding and certificate enrollment using Rusty TAK's generated onboarding package, establish a live mTLS CoT connection, and verify every checkpoint on the checklist end-to-end on the device. Visually inspect screenshots of the live Android ATAK map and UI captured via `adb exec-out screencap -p` during On-Device QA, because ATAK renders its map on an OpenGL surface that `uiautomator` and server logs cannot verify (catching symbology rendering issues or stray dialogs). Every checkpoint is a required pass gate, and the checked-off checklist with observed on-device evidence must be included in the PR body before opening or merging any PR targeting `main`. Synthetic E2E tests alone are never sufficient.

| Work | Repository skill |
| --- | --- |
| Comparing servers or testing a TAK client | [TAK interoperability](.agents/skills/tak-interoperability/SKILL.md) |
| Designing or implementing a Rust server change | [Rust TAK development](.agents/skills/rust-tak-development/SKILL.md) |
| Assessing a government requirement or recording evidence | [Government requirements](.agents/skills/government-requirements/SKILL.md) |

## Agent skills

The repository includes the 27 skills in Matt Pocock's release manifest at commit `1fffdf0c54d934d4cde43044cdf7477ec5284dfd`. Their MIT license accompanies the local copies. [Upstream manifest](https://github.com/mattpocock/skills/blob/1fffdf0c54d934d4cde43044cdf7477ec5284dfd/.claude-plugin/plugin.json) · [Installed skills](.agents/skills/) · [License](.agents/skills/LICENSE-mattpocock.md)

Use the [local tracker conventions](docs/agents/issue-tracker.md) for planning and the [triage labels](docs/agents/triage-labels.md) when triaging. See the [domain documentation layout](docs/agents/domain.md) when recording terminology or design decisions.
