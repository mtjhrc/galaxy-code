# galaxy-code-protocol

This crate defines the "types" for the protocol used by Galaxy Code, which includes both "internal types" for communication between `galaxy-code-core` and `galaxy-code-tui`, as well as "external types" used with `glxy app-server`.

This crate should have minimal dependencies.

Ideally, we should avoid "material business logic" in this crate, as we can always introduce `Ext`-style traits to add functionality to types in other crates.
