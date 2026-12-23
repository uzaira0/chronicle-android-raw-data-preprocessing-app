# Saved review v20 and reconstruction v26 bases

`review-base.bin` and `reconstruction-base.bin` were written by the native runner
(`examples/profile_execute_workspace_native.rs --export-review-bases-dir`) from the synthetic
`usage.csv` with `options.json`, with the runtime's envelope
(the 40-byte `CHRRVR02`/`CHRRXR02` header and the scientific-preflight trailer) removed, so each
file is the kernel base exactly as that build encoded it, in that build's formats (`CHRRB020`,
`CHRRX026`). `tests/saved_bases_from_an_earlier_build.rs`
checks that a later build ignores them and rebuilds from the source file.
