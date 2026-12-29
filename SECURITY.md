# Security policy

## Reporting

Report suspected vulnerabilities privately through GitHub's security-advisory flow for
`dekopon-agents/dekopon-provider-ripgrep`. Do not include private piped input in a public
issue. Every published version of this repository is immutable; a fix is released as a new version
and never by replacing bytes already published under an existing one.

## Authority boundary

`ripgrep.search` searches only the SDK's piped stdin reader. Its closed JSON proposal supplies
search options, never text or a path, and it declares no import beyond stdio.

`ripgrep.search-workspace` searches the conversation's workspace pool. Its closed JSON proposal
supplies search options, `paths`, workspace paths, and `globs`, never text. It reads the pool through
`dekopon:storage/workspace` only (`open`, `read-at` and `list`) and calls nothing that writes. The
pool is the one the broker prepared from the attested conversation; nothing in the proposal names
it. Each path is an argv word the guest passes to `open` or `list` after dropping `.` and empty
components, or, when it names nothing and holds `*`, `?` or `[...]`, a name `list` returned; the host
checks it against the pool and refuses `..`. The broker grants the
workspace only to this capability, read-only, so `ripgrep.search` keeps no storage.

Handwritten provider code performs no WASI filesystem, mmap, network, HTTP, subprocess,
environment, clock, random or JavaScript operation; the directory walk is over the workspace
interface. The decoded component imports mandatory `dekopon:stdio/streams@0.1.0` and
`dekopon:storage/workspace@0.2.0`, and exports `describe`, `invoke`, and `run-command`;
`commandWords` is `["rg"]`. Stdin and stdout are host-controlled streams, not grants to files.

`run-command` is the `rg` word. It reads argv and the boolean `stdin-piped` marker only, and either
renders clap help/version/usage — which authorizes nothing — or proposes `ripgrep.search` (no
`PATH`, or `PATH` `-`) or `ripgrep.search-workspace` (any other `PATH`), authorized by the broker
exactly as a direct call. `-g` only narrows which files a directory walk opens, and may name a
dotfile. No other filesystem flag (`-t`, `--hidden`, `-u`, `--no-ignore` and the rest) is accepted.

The security boundary is the validated component plus a correctly configured Dekopon host:

- the host enforces 1,048,576-byte serialized proposal input, 64 MiB linear memory,
  350,000,000 fuel for release invocations, and a 30-second deadline; stdout is a stream;
- for `ripgrep.search-workspace` the host also enforces the pool, read-only access, and the
  per-invocation storage budgets (bytes read, host calls); past one it fails the invocation;
- the provider enforces closed search options, pattern/context/count limits, 64 globs of 1,024 bytes, regex
  nesting/program/cache limits, and a 15 MiB grep-searcher heap limit;
- the broker separately authenticates callers, authorizes each capability, and constrains an
  invocation. The component itself grants nothing.

Compilation is outside invocation fuel/deadline accounting. A deployment should admit only a
reviewed component digest and keep its Wasmtime compilation cache owner-writable only.

## JSON proposal and stream boundary

The SDK parses `input-json` into the closed typed schema; malformed JSON, unknown properties,
invalid ranges and incompatible options are rejected. The only required member is `pattern`,
plus `paths` for `ripgrep.search-workspace`.
The proposal is bounded separately from stdin. Duplicate JSON object keys retain the last value
after parsing; producers must emit unique keys. No JSON result envelope is returned.

`grep_searcher::Searcher::search_reader` consumes the stdin reader, or a reader over `read-at`
slices of one workspace file, and writes selected matching and context text lines to stdout,
without buffering the complete default-mode input. BOM sniffing, transcoding and mmap are disabled.
Binary detection is off for stdin, except that `count` ends a line at a NUL byte as ripgrep does; for workspace files it is ripgrep's: a walked file stops at a
NUL byte, and a file named as an operand reports a NUL instead of printing its lines. The matcher
bounds regex nesting to 64, program size to 4 MiB, DFA cache to 2 MiB, and pattern length to 4,096 UTF-8 bytes; PCRE2,
look-around and backreferences are unavailable. Context is bounded to 200 lines per side.
Neither search sets a match limit by default. An explicit `max_results` takes 1–1,000 matches
as ripgrep `-m` counts them (matching lines, or under `-U` possibly each occurrence).
The searcher heap limit is 15 MiB. Longer records fail cleanly.
**When the `-U` pattern can match a newline, multiline search takes stdin, or each file,
only under 15 MiB, and fails from there up** because cross-line matching needs the whole input, as with
ripgrep's multiline mode. A `-U` pattern that cannot match a newline is searched line by line under
the 15 MiB line limit, reads past 15 MiB, and prints what native rg prints. Over-limit search exits
2 with a bounded stderr message naming at most the workspace path and the limit (a glob that does
not parse is named too); it never emits
input or a JSON envelope as an error.

A match exits 0. No match, including an empty pipe, is guest exit 1. Missing required stdin,
malformed usage, and any workspace path that failed exit 2. A closed stdout reader
exits 141 and supersedes other provider errors. SDK `Failure` currently writes an empty line to stderr for valid no-match; it
never includes the pattern or stdin bytes. Fuel exhaustion, deadline, and memory traps remain host
failures, not guest statuses. The broker still audits and authorizes the proposal; a streamed
stdout line is not an independent authority decision.

## Supply chain and release

`Cargo.lock` pins every transitive version/checksum. Direct SDK, ripgrep, Serde, wit-bindgen, and
testkit pins are exact. `cargo-deny` limits registries, licenses, advisories, and forbidden
packages. CI rejects any tracked `*.wasm`, validates both core
and component modules, checks the declared stdio and workspace imports, and checks decoded WIT.
All third-party Actions are full commit SHAs.

The release workflow:

1. accepts only an annotated `v<version>` tag whose peeled commit declares that exact crate version
   and is in `main`;
2. runs all source/component/host/resource/license gates and compares two clean Rust 1.98.1 builds;
3. verifies the byte-exact MIT/Apache/WHATWG notice bundle embedded in the Wasm, then attests
   exactly `ripgrep-provider.wasm` and its SHA-256 file;
4. creates a run-marked draft, then pushes directly to that version's sole immutable
   `ghcr.io/dekopon-agents/provider-ripgrep:<version>` tag;
5. verifies the one `application/wasm` layer, artifact type, digest, BSD-inclusive SPDX annotation,
   embedded-notice annotation, and anonymously pulled bytes;
6. publishes release notes containing the OCI manifest digest, limitations, and the complete
   byte-exact distribution-license bundle, then finalizes the GitHub release as the transaction's
   last mutation.

No `latest`, temporary, or staging OCI tag is created. Failure cleanup resolves only the exact
run-marked draft and the manifest this run pushed, verifies run ownership plus that version's sole
tag, and preserves anything it cannot prove belongs exclusively to that failed run — every
predecessor's release and package version included. Published release bytes
are immutable; recovery requires a new version.
