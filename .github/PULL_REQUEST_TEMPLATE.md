## Summary

<!-- Concise summary of the change, affected files/modules, or diagram. -->

## Evidence

- **Before:** <!-- failing test, command output, or screenshot (synthetic data only) -->
- **After:** <!-- passing test, command output, or screenshot (synthetic data only) -->

### Verification checklist

- [ ] `cargo fmt --all --check`
- [ ] `cargo test --locked`
- [ ] `cargo clippy --locked --all-targets -- -D warnings`
- [ ] Frontend build / integration checks run if applicable (`pnpm build`, `check_isolation.py`, `check_admin_console.py`, `check_cli.py`)
- [ ] Only synthetic data included (no real certificates, secrets, host paths, or operational coordinates)

## Merge Danger

**Door:** <!-- one-way or two-way -->

**Blast Radius:** <!-- e.g., low / moderate / high — brief note on scope and rollback -->
