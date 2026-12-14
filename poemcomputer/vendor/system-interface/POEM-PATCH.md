Based on crates.io system-interface 0.27.3 (licenses retained).

The only source patch is fs/fd_flags.rs: Windows fd-flag changes retain the
original handle's WRITE_ATTRIBUTES capability instead of always requesting
it when reopening the handle. This fixes the reproduced WASI path_open
access-denied error with a genuinely read-only AppContainer ACL, without
granting write access to file attributes or content.

Regression: poem-plugins::wasm::tests::wasi_preview1_reads_from_a_real_read_only_preopen
