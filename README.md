# Tyvera

Tyvera is an independent, statically typed programming language being rebuilt
from the ground up. Its design draws on B, ABC, Modula-3, and Go without aiming
for source or runtime compatibility with them.

## Current implementation

The repository currently contains a tested front end: a UTF-8 lexer,
byte-based source spans, diagnostics, an abstract syntax tree, a Pratt parser,
a source-module graph loader, an initial type checker, and a small
`lex`/`parse`/`check`/`modules`/`run` command-line tool. A Cranelift-backed JIT
can execute the supported scalar subset through `tyvera run`; the entry point
is `fn main() -> Int`.
It accepts the grammar in
[`docs/language-v0.md`](docs/language-v0.md).

This is **not yet a complete compiler**. Cross-module checking currently
supports calls to public functions whose signatures use built-in or otherwise
module-independent types. Imported types, constants, re-exports, generic type
checking, integration of the runtime and heap with compiled programs,
language-level structured concurrency, and the standard library remain to be
implemented. The Rust runtime crate has an early cooperative executor and heap
prototype, neither of which is yet used by compiled Tyvera programs.
`tyvera parse` checks syntax only. `tyvera check` validates local rules and
public imported function calls with module-independent signatures. `tyvera run`
JIT-compiles the supported integer, floating-point, Boolean, local-variable,
direct-call, and basic-control-flow subset from the whole source graph.
`tyvera object` emits a host-native object file, and `tyvera build` links a
Windows x64 console executable when Visual Studio Build Tools and the Windows
SDK are installed. These back ends still reject strings, aggregate values,
generic declarations, and most runtime features.

## Build and use

Requires Rust and Cargo (edition 2024 support).

```powershell
cargo test
cargo run -- parse examples/hello.tyv
cargo run -- check examples/hello.tyv
cargo run -- modules examples/modules/main.tyv
cargo run -- run examples/arithmetic.tyv
cargo run -- object examples/arithmetic.tyv arithmetic.obj
cargo run -- build examples/arithmetic.tyv arithmetic.exe
cargo run -- lex examples/hello.tyv
```

The command-line tool also supports `tyvera --help` and `tyvera --version`.

## Design and status

- [`docs/language-v0.md`](docs/language-v0.md): current syntax draft and
  language commitments
- [`docs/design.md`](docs/design.md): architecture decisions and implementation
  gates
- [`LICENSE`](LICENSE): GNU GPL version 3

The rewrite branch preserves the repository's Git history and GPLv3 license,
but its source tree starts from the reset commit rather than the legacy
implementation. See the design document for the remaining work before Tyvera
can be considered a native compiler and runtime.
