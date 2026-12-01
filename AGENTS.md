# SQLTools Rust

Use the five project skills in `.agents/skills` for Rust, module boundaries,
readability, background work, and verification. They originate in DB MCP
and include recommendations specific to an MCP server. For this desktop
application, a worker owns a single interactive Oracle session and keeps its
transaction and bind variables between worksheet commands.

Application code and tests are Rust. Keep database I/O out of the UI thread.
Preserve explicit transaction boundaries. Never log credentials, descriptors,
SQL, bind values, or results. Do not automatically retry submitted statements.
Use a disposable database for live integration tests.

Run `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`,
and `cargo test --all-targets --locked`.
