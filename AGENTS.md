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

## ARHOCH project context

This repository is part of ARHOCH. Use `sqltools-rust` as its Context MCP
`project_id`. The designated developer portal is `dev.arhoch.com`.
Verify the URL before adding it to public material.

After following the local reading instructions, load the applicable context
before architecture, product, documentation, branding, or distribution decisions.

1. Call `search_context` with `{"action":"list_rules","project_id":"sqltools-rust"}`
   to read the effective project rules.
2. Call `search_context` with `{"project_id":"sqltools-rust","scope":"shared","kind":"note","query":"<topic>","limit":2}`
   for ARHOCH guidance. If the shared scope is unavailable but the server
   responds, use `project_id` `arhoch-global` with `scope` `project`.
3. Call `search_context` with `{"project_id":"sqltools-rust","scope":"project","kind":"note","query":"<project topic>","limit":3}`
   for project guidance. Open applicable pages with `open_reference`
   using the result's owning `project_id` and its `page_reference_id` as
   `reference_id`. Set `include_timeline` to `false` and follow `next_cursor`
   if needed. Check the status, authority, and scope of any guidance or exception.
4. If Context MCP is unavailable, follow the local instructions and record the
   limitation when it affects the work. Refer decisions requiring approval to
   the authorized owner.

After relevant work, record durable facts, approved decisions, and reusable
solutions. Search for the canonical page first. To revise it, use
`record_context` with its `investigation_id`, current `entry_id` in `supersedes`,
complete revised body, and a fresh `idempotency_key`. Retry an uncertain
write with the same key and arguments. Keep project knowledge in `sqltools-rust`
and shared guidance in `arhoch-global`. Respect existing permissions and approvals.
