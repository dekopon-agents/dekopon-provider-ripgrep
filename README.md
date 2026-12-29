# Dekopon ripgrep provider

Two Low-risk, read-only, idempotent typed capabilities share Rust's `grep-regex` and `grep-searcher` reader interface and stream text lines to stdout as the reader advances, with a `--` line between non-adjacent context groups as in rg; no JSON results or virtual documents are accepted.

- `ripgrep.search` searches **only piped stdin**. It imports nothing beyond stdio and needs no grant.
- `ripgrep.search-workspace` searches or lists files and directories in the conversation's workspace pool, read through `dekopon:storage/workspace` only. It never writes, and the broker must grant it the workspace read-only.

The closed `ripgrep.search` input is:

```json
{"pattern":"needle","mode":"regex","case":"sensitive","word":false,"line":false,"multiline":false,"invert":false,"context":{"before":0,"after":0},"line_number":false,"files_with_matches":false,"count":false}
```

For a search, `ripgrep.search-workspace` takes the same members plus `paths`, one or more non-empty workspace paths, and `globs`, up to 64 file globs of at most 1024 bytes each.

```json
{"paths":["crates/"],"pattern":"needle","line_number":true,"globs":["*.rs","!tests"]}
```

To list workspace files, set `files` to true and omit `pattern`. Use `"paths":[]` for the workspace root. For example, `rg --files src -g '*.rs'` requests `{"files":true,"paths":["src"],"globs":["*.rs"]}`.

For a search, only `pattern` (and `paths` in the workspace) is required. `mode` is `regex` or `fixed`; `case` is `sensitive`, `insensitive`, or `smart`. `word` and `line` cannot both be set; `multiline` cannot combine with `line` or `invert`, nor `count` with `files_with_matches`. The pattern is 0–4096 UTF-8 bytes, and an empty one matches every line; context counts are 0–200 each, and the lines kept for `before` count toward the 15 MiB line heap limit below and are rescanned at each read, so a large `before` over tens of megabytes of long lines can spend the host's fuel; a match in piped text prints as soon as its line arrives, except that once the lines kept for `before` pass 64 KiB, `rg` waits for a full buffer or the end of input. Both searches return all matches unless you set `max_results` (`-m NUM`) to 1–1000. The limit applies to piped text or to each file and counts matching lines, or under `multiline` possibly each occurrence (a match spanning lines counts once). Rust regex syntax does not include PCRE2 look-around or backreferences. The host independently bounds wire size, fuel, memory, time, output and workspace reads. Default reader search retains bounded working memory (including a 15 MiB line heap limit), not a whole input buffer. When the `-U` pattern can match a newline, multiline search takes stdin, or each file, only under 15 MiB, and fails from there up with a clear stderr message, since cross-line matching needs the whole bounded input. A `-U` pattern that cannot match a newline is searched line by line, reads past 15 MiB, and prints what native rg prints. For unterminated final matching lines, stdout adds a newline.

`rg` maps the supported ripgrep flags (`-F`, `-i`, `-S`, `-s`, `-w`, `-x`, `-U`, `-v`, `-A`, `-B`, `-C`, `-m`, `-n`, `--files`, `-l`, `-c`, `-g`, `--sort path`) to the same typed input. When searching for a pattern with no `PATH`, or the single `PATH` `-`, `rg` proposes `ripgrep.search` over piped stdin; `-l` then prints `<stdin>`. With any other `PATH`, it proposes `ripgrep.search-workspace` and leaves piped stdin unread. Every other ripgrep flag is a usage error, among them `-t`, `--iglob`, `--hidden`, `-u`, `--no-ignore`, `-H`, `-I`, `-N` and `--sort` with another key. `--help` and `--version` render at status 0. A match exits **0**. No match, including an empty pipe, exits **1** with no stdout. Missing required stdin and invalid patterns exit **2**. Output streams as fast as the reader accepts it. A closed downstream reader exits **141**. In a pipeline, use `cat big | rg needle | head -5`.

`rg --files [PATH]...` lists one file per line in workspace search order. It reads directory entries and file metadata only, so empty and binary files are included. Every operand is a path. An explicit `-` prints `<stdin>` without reading it. With no paths it lists the workspace, even with text piped in. It prints `src/a.rs` where `rg --files .` prints `./src/a.rs`. Use `-g` to filter the walk as for a search. Omit `-l` and `-c`, which require matches. Listing exits **0** for any files, **1** for none, or **2** for a path error after continuing with the other paths.

Workspace paths print as ripgrep 16 prints `rg --no-ignore --sort path PATTERN PATH...`, byte for byte:

- operands are searched in argv order; a directory is walked depth-first, entries in byte order of name, skipping names that start with `.`;
- a line carries a `PATH:` prefix (`PATH-` for context) when any operand is a directory or there is more than one operand; with `-n` the line number follows;
- paths print as given and joined with `/`, so `rg needle ./src` prints `./src/a.rs:...`; the lookup drops `.` and empty components, so `.` is the pool root;
- a walked file with a NUL byte before its first match is skipped; one after a match prints rg's `PATH: WARNING: stopped searching binary file after match (found "\0" byte around offset N)`; a file named as an operand prints rg's `binary file matches (found "\0" byte around offset N)` instead of its lines;
- `-m NUM` counts per file and has no default limit;
- `-c` prints `PATH:N` for each file with a match, and only `N` for one file or for piped text: the lines that match (with `-v`, that don't), or, when a `-U` pattern can match a newline, the matches. `-m` caps it. A walked file with a NUL byte has no count. Of `-c` and `-l`, the last one given holds;
- `-g GLOB`, as often as wanted, picks the files a directory walk searches, by ripgrep's own rules (its `ignore` crate): the last glob that matches holds, `!GLOB` leaves out, a glob without `/` matches a name at any depth, one with `/` matches from the workspace root, and a glob that matches a dotfile finds it. A directory left out is not listed. A file named as an operand is searched, and a directory so named is walked, whatever the globs say of it. Piped text ignores them, but a bad one is still refused;
- an operand with `*`, `?` or `[...]` in it that names no file or directory is expanded as Bash expands it: in byte order, one level for each `/`, with `**` as `*`, and names that start with `.` only for a pattern that does. The files it finds count as operands. If nothing matches, the operand is `not-found`. One that names something, such as `app/[id]`, is searched as it is. Braces and classes such as `[[:digit:]]` are not expanded;
- a path the workspace refuses (`not-found`, `invalid-path`, `..` among them), or a file over the 15 MiB limits (a line, the lines kept for `-B` or `-C`, or a `-U` file; a last line with no newline, and a `-U` file, must be under 15 MiB), prints `rg: PATH: ` and the reason on stderr, and the search goes on; past a limit the rest of that file is not searched, and the message says so; the exit is then **2**;
- a per-invocation workspace budget (bytes read, host calls) is the host's: past it the broker fails the invocation, never a silently shortened search.

Two differences from plain `rg`:

- no BOM handling: ripgrep strips a UTF-8 BOM and decodes BOM-marked UTF-16, while this searcher keeps `encoding(None)` and `bom_sniffing(false)`, so a UTF-8 BOM stays in the first line (`^needle` misses line 1, and a match there prints the BOM bytes);
- no ignore file is read (`.gitignore`, `.ignore`, `.rgignore`). Native rg applies `.gitignore` only inside a git repository, and a workspace checkout holds tracked files, so there `rg` and `rg --no-ignore` agree.

## Build and validate

The component is built with `/path/to/provider-workflows/build.sh` (inspect that script before running it). Run `cargo fmt --all --check`, `cargo check --locked --all-targets --all-features`, `cargo check --locked --target wasm32-unknown-unknown`, `cargo clippy --locked --all-targets --all-features -- -D warnings`, `cargo test --locked --all-features`, and `cargo deny --all-features check bans licenses sources advisories`. Validate and decode the freshly built Wasm using `wasm-tools`, and point `DEKOPON_PROVIDER_COMPONENT` at it for the real-component testkit conformance and stream tests. The testkit captures status/stdout/stderr without any storage grant, so it runs `ripgrep.search` and checks that `ripgrep.search-workspace` is refused there; `tests/workspace.rs` runs the path walk natively over an in-memory pool, and `DEKOPON_BROKERD=/path/to/dekopon-brokerd python3 tests/verify_broker.py` runs the same reference tables through a real broker of the pinned release, with the workspace granted read-only, offline, and then lines just under and just over the 15 MiB limit, by path and piped. The SDK, testkit, and broker host are pinned to the published 0.128.0 crates on crates.io.

Project-authored source is MIT OR Apache-2.0 licensed. No release or deployment is performed by these tests.
