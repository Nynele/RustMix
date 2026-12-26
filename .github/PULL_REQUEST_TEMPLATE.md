## Summary

<!-- Briefly describe what this PR changes and why. -->

## Linked Issue

<!-- Reference the Linear issue, e.g. RMX-3. -->
Linear: RMX-

## Scope & Honest Limitations

<!-- Note any Phase 1 (driverless) vs Phase 2 (virtual driver) boundaries, or overlap with other open PRs. -->

## Checklist

- [ ] Targets `development` (unless promoting `development` → `beta` or `beta` → `main`)
- [ ] Branch name follows `nynele/rmx-<issue>-<slug>`
- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] `cargo test --workspace` passes (tests added/updated where appropriate)
- [ ] Windows CI is green
- [ ] Sourcery review findings addressed or replied to
- [ ] Honest scope (no simulated or overstated capabilities)
- [ ] Screenshots attached (if UI changes)
