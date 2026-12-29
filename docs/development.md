# Development, testing and tooling

A broad overview of how ORC-TUI is developed, verified and profiled, and the tools used along the way.

## How the project is developed

ORC-TUI is a human-directed Rust project built with a small dependency tree (`ratatui`, `unicode-width`,
and `signal-hook` on Unix) and a bias toward keeping the binary small, fast and easy to audit.

**Gemini Neon** and **Claude Opus** (5.5, then 5.6) have been used throughout development to write code,
profile and benchmark changes, and review pull requests, often cross-checking each other's proposals and
diffs. A person decides what gets built and merges every PR. The working habits:

- **Profile before rewriting:** Performance and memory changes are measured on scratch builds against
  the real CD data (`OBJ.aaa` and `CNT.IDX`) before committing to a refactor, keeping only ideas whose
  measured payoff justifies their complexity.
- **Small, stacked PRs:** Larger architectural changes (such as moving to a flat chapter arena, adding
  the search pre-filter, pointing laid-out lines directly into chapter text, and removing `mimalloc`)
  are split into focused PRs that each keep the app working and testable on their own.
- **Independent review:** PRs are reviewed line by line for invariants, boundary conditions (UTF-8
  boundaries, damaged files, integer ranges, TUI column alignment) and missing tests before merging.
- **Check against the real data:** The CD's data never changes, so an edge case is looked for there before
  code is added to handle it. A damaged file must still give an error rather than a crash.
- **Strict defaults:** `Cargo.toml` enables clippy warnings for `undocumented_unsafe_blocks`,
  `unwrap_used`, `dbg_macro` and `todo`, and CI turns every clippy warning into an error.

## Testing

### Unit and screen tests (`cargo test`)
Fast, self-contained tests run without the CD's data files. They cover:
- LZ77 decompression, phrase expansion, Windows-1252 conversion, record decoding and the contents index,
  including damaged and truncated inputs.
- Word wrapping, alignment, page markers, non-breaking spaces, search matching, snippets and
  multi-threaded search ordering.
- Bookmarks, margin notes, settings, copying the CD's data and the TUI's windows, drawn in memory
  through `ratatui::backend::TestBackend`.
- Process-isolated memory tests (`src/allocator.rs`) verifying that freed large blocks and closed
  chapters return anonymous RSS to the OS on Linux (both glibc and musl).

They don't cover opening `OBJ.aaa` itself: its container, B-trees, topic index and links. A made-up file to
test those would need an encoder about as big as the decoder, so only the tests below run that code.

### Real CD tests (`--ignored`)
Tests marked `#[ignore]` run against the original `OBJ.aaa` and `CNT.IDX`. CI doesn't have the CD's data,
so they're run by hand before any change to `src/orc`, the layout or the search is merged:

```sh
ORC_DATA=/path/to/data cargo test --release -- --ignored
```

They check:
- FNV-1a checksums of the decoded text, topic titles, fonts, book groups and library entries, so a
  refactor can't alter the output unnoticed.
- That all 9,920 cross-reference links lead somewhere, and that the 9,341 page numbers in the indexes lead
  to the right page.
- That normal and reduced-memory modes read the same text, and that a changed file is noticed.
- Searching a book, and drawing every screen at many terminal sizes.

### Differential, visual and mutation checks
- **Differential tests:** Fast loops (`lz77_into`, `phrases::Text`, `may_match`) are compared against plain
  reference implementations across thousands of random inputs, as part of `cargo test`.
- **Damaged files:** A scratch test opens and reads many randomly damaged copies of the CD's data, looking
  for crashes and hangs. It counts only once it has caught checks removed on purpose.
- **Side-by-side comparison:** Larger layout and reader changes are compared cell by cell against
  `main` across every chapter, multiple widths, and live terminal captures.
- **Mutation testing (`cargo-mutants`):** Used on changed modules to inject single-line faults (such as
  flipping `<` to `<=` or dropping conditions) and add tests for any mutation that could change visible
  behavior.

## Profiling and benchmarking

Performance history is recorded in [docs/performance.md](performance.md), measured on Linux musl
release builds with scratch benchmark harnesses (medians of 7 to 9 rounds on the real CD data) that aren't
part of the application.

### CPU and hardware counters
- **`perf`** (`perf stat`, `perf record -g`, `perf report`) — CPU hotspots, IPC, branch misses and L1
  cache misses (with `kernel.perf_event_paranoid = 1`, and optionally `kernel.kptr_restrict = 0` for
  kernel symbol names).
- **`cargo-flamegraph` / `flamegraph` + `inferno-*`** — generating flamegraphs from `perf` captures.

### Memory and allocations
- **`heaptrack`** (`heaptrack -r` and `heaptrack_print`) — exact allocation counts, temporary
  allocations, peak heap and allocation call stacks on glibc builds.
- **`/proc/self/status`** (`VmRSS`, `RssAnon`, `VmHWM`) — measuring process RSS and verifying memory
  return to the OS on both glibc and static musl builds.

### Deterministic profiling and syscall tracing
- **`valgrind`** (`cachegrind`, `callgrind` + `callgrind_annotate`) — repeatable instruction, branch and
  cache counts, on the static musl binary. Its heap tools (`dhat`, `massif`) can't see a static binary's
  allocations: use `heaptrack` on a glibc build for those.
- **`strace`** — checking syscalls (`open`, `read`, `mmap`/`munmap`) on startup and mode switches.

### Benchmarking
- **`hyperfine`** — CLI wall-clock A/B benchmarking with warmup and statistical summaries.
- **Scratch Rust harnesses** — `std::time::Instant` loops for measuring internal operations (`Title::open`,
  decoding, layout and search) directly on the release binary.

### Binary size and assembly inspection
- **`cargo-bloat`** — release binary size breakdown by crate and monomorphized function.
- **`cargo-asm`** (or `cargo-show-asm`), **`llvm-objdump` / `objdump`**, **`nm`** and **`size`** —
  checking generated assembly, SIMD auto-vectorization, branchless codegen and section sizes.

## Builds, CI and release tooling

- **Formatting and linting:** `cargo fmt --check` and
  `cargo clippy --locked --all-targets -- -D warnings`, checked on Linux (glibc and musl) and across
  Windows (`x86_64-pc-windows-gnu`) and macOS (`x86_64-apple-darwin`, `aarch64-apple-darwin`) targets.
- **Static Linux builds:** Built and tested locally and in CI with `musl-gcc` and the
  `x86_64-unknown-linux-musl` target.
- **Releases (`.github/workflows/release.yml`):** Builds the Linux (musl), Windows (`msvc`) and universal
  macOS downloads, each with its third-party licenses.
- **Cross-building and Windows testing:** `cross-build.sh` uses **`cargo-zigbuild`** and **Zig** to
  build Windows (`x86_64-pc-windows-gnu`) and universal macOS (`universal2-apple-darwin`) binaries from
  Linux; Windows test binaries are also run locally under **Wine**.
- **CI (`.github/workflows/ci.yml`):** Runs Linux glibc + musl tests and multi-target clippy on pushes
  and PRs, with a manual `workflow_dispatch` matrix covering `ubuntu-latest`, `windows-latest` and
  `macos-15-intel` before releases.
- **Other tooling:**
  - **`gh`** — GitHub CLI for inspecting, reviewing and managing PRs and workflow runs.
  - **`cargo-about`** — generates `THIRD-PARTY-LICENSES.md` from `about.toml` and `about.hbs` for
    release archives.
  - **`vhs`** — re-records `docs/demo.gif` and `docs/screenshot.png` from `docs/demo/demo.tape`.
