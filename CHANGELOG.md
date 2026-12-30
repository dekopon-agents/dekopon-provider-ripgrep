# Changelog

## [0.16.0] - 2026-12-30

- Show how to install ripgrep and run a first search in Dekopon (#39)

## [0.15.0] - 2026-12-29

- feat: list workspace files with rg --files (#38)

## [0.14.0] - 2026-12-29

- Stream all piped rg matches and treat an empty pipe as no match (#37)

## [0.13.0] - 2026-12-28

- Propagate ripgrep integration setup failures to the calling tests (#36)

## [0.12.0] - 2026-12-27

- Build both rg search proposals directly from parsed options (#35)

## [0.11.0] - 2026-12-26

- `rg PATTERN` with nothing piped in says how to search the workspace (#34)
- Release from main, without a pull request (#33)

## [0.10.0] - 2026-12-25

### Added

- `rg -g GLOB` picks or leaves out files, `rg -c` counts matching lines, and a path with `*`, `?` or `[...]` is expanded as in Bash.

### Changed

- `rg` searches lines of up to 15 MiB, not 1 MiB.

### Fixed

- `rg ''` matches every line, and each refusal names what it refused.

## [0.9.0] - 2026-12-23

### Changed

- `rg -A`, `-B` and `-C` take up to 200 lines of context instead of 8, and the 1 MiB refusal names the lines kept for `-B` or `-C` as a cause.

## [0.8.0] - 2026-12-23

### Changed

- **Breaking:** the provider needs a broker that serves `dekopon:storage` 0.2.0; an older broker does not load it, `rg` over a pipe included. Searches print what they printed in 0.7.0.
- Update the SDK and test harness to Dekopon 0.128.0.

## [0.7.0] - 2026-12-15

### Added

- `rg PATTERN PATH...` searches the conversation's workspace under a separate read-only `ripgrep.search-workspace` capability, with ripgrep's path-mode output; `-n`, `-l` and `--sort path`.

## [0.6.4] - 2026-12-08

### Fixed

- `rg -U -m N` stops after the same matches native rg does, and the schema text agents read says so.

## [0.6.3] - 2026-12-08

### Fixed

- `rg` prints context separators, drains trailing context after the `-m` result limit so a capped search still shows the lines around its last match, and exits 2 when the search fails.

### Changed

- Bump serde_json to 1.0.157 to clear RUSTSEC-2026-0649, -0650 and -0659.
- Keep release tooling on the current shared workflow revision.

## [0.6.2] - 2026-12-06

- Update the SDK and test harness to Dekopon 0.106.0 and patched Wasmtime.

## [0.6.1] - 2026-10-08

- Pin the published provider SDK, testkit, broker host, and carried Dekopon crates to 0.36.0;
  preserve stdin-only search, resource limits, and the existing component interface.

## [0.6.0] - 2026-10-03

- Move to the published provider SDK and testkit 0.31.0, adopting typed streaming stdio for
  stdin-only search and the `rg` command without ambient filesystem access.

## [0.5.0] - 2026-09-20

- Move to provider SDK 0.18.0, isolate concurrent test hosts' compilation caches, and update
  the test host's rustls to fix RUSTSEC-2026-0285; no caller-facing behavior changes.

## 0.4.0

- Move to `dekopon-provider-sdk 0.15.0`. `CommandInvocation` gains `secret_use`, named `None` at the
  one call site that builds one by hand; this provider proposes no secret use. `run_command` and
  `export_provider_with_cli!` are otherwise unchanged.
- Delete `.github/workflows/recover-v0.1.0.yml`, a one-shot `workflow_dispatch` recovery job pinned
  to the exact run/job/asset IDs of the original `v0.1.0` release incident and to the toolchain it
  used (Rust 1.97.0, wasm-tools 1.236.1); `ci.yml` and `release.yml` are unaffected. Drop the
  matching "residual finalizer" gates from `scripts/validate-workflows.sh` along with it — they
  existed only to pin that file's byte-for-byte content — and keep the CI/release SHA-pinning,
  interlock, and OCI-verifier self-test gates.
- Update `scripts/assert-lock-and-feature-graph.sh`, `scripts/check-third-party-notices.sh`,
  `scripts/inspect-component.sh`, and `THIRD_PARTY_NOTICES.md` to require and describe
  `dekopon-provider-sdk`/`dekopon-provider-sdk-testkit` 0.15.0 rather than 0.13.0. The vendored
  `dekopon:provider/provider-cli@0.3.0` WIT text is unchanged.

## 0.3.0

- Add the `rg` command word, exported through `run-command` in the `provider-cli` world. It parses
  ripgrep's own spellings for exactly what `ripgrep.search` accepts — `-F`, `-i`, `-S`, `-s`, `-w`,
  `-x`, `-U`, `-v`, `-A`, `-B`, `-C`, `-m` — over the text piped into the word, with an optional
  `PATH` that only labels that text. Help and usage errors render in the guest at status 0 and 2;
  every other ripgrep flag is a usage error naming it. `invoke` and its closed input are unchanged.
- Declare `commandWords: ["rg"]` in the manifest. A Dekopon release after 0.13.0 refuses a provider
  with capabilities and no command word.
- Generate this crate's own bindings with `wit-bindgen 0.62.0` for a local `provider` world that
  includes `dekopon:provider/provider-cli@0.3.0`; the verbatim SDK WIT moves to
  `wit/deps/provider.wit`. The export glue expands in this crate, so `unsafe_code` is `deny` with
  the two generated modules exempt, rather than `forbid`.
- The component and raw-host gates now require the `run-command` export, and the raw gate drives
  `rg --help` and one piped proposal through Wasmtime.

## 0.2.0

- Move to `dekopon-provider-sdk 0.13.0` and `dekopon:provider@0.3.0`, and rebuild the component.
  The 0.13.0 broker host drops the `idempotency` capability classification, and the SDK's decoder
  for it in an old component's manifest is removed in the release after 0.13.0.
- Remove `idempotency` from the `ripgrep.search` capability, the manifest snapshot, and its tests.
- Move the pinned toolchain to Rust 1.98.1, wasm-tools 1.259.0, Wasmtime 48.0.2, and wit-bindgen
  0.62.0, in lockstep. The declared MSRV is the pinned toolchain, so the separate MSRV job is gone.
- Replace the retired `dekopon-run` host with `dekopon-provider-sdk-testkit 0.13.0`. The direct-host
  and resource-limit shell suites are now `tests/broker.rs` cases against `FakeBroker`, which is the
  broker's own Wasmtime host rather than a second one, and they keep every fuel, memory, wire,
  context, thousand-result, multiline and dense-submatch bound. A tight-budget case replaces the
  removed `BrokerProviderRegistry::metrics` fuel counters by proving the ceiling actually binds.
- Generalize the release workflow to any `v<version>` tag: the version comes from `cargo metadata`,
  the GHCR preflight requires only that this version's OCI tag is absent rather than the whole
  package, the publish and finalize gates identify this run's package version by digest and tag
  instead of asserting the package holds exactly one, and rollback deletes only the version this
  run pushed.

## 0.1.0

- Add the import-free `ripgrep.search` capability over bounded caller-fed virtual documents.
- Add exact ripgrep/SDK pins, closed semantic validation, deterministic context/submatch/truncation,
  and static non-reflective errors.
- Add native, adversarial, raw component, direct host, FakeBroker, resource, WIT/import, size,
  supply-chain, reproducibility, CI, and immutable release gates.
- Index and lazily normalize context, defer record/submatch materialization past output truncation,
  and measure high-result/context/near-output fuel at the component host boundary.
- Embed the complete MIT/Apache/WHATWG distribution-license bundle in the Wasm and release
  documentation, with a BSD-inclusive OCI SPDX expression.
