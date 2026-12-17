# Oracle thin driver

This directory contains the library and documentation from the published
oracledb 26.0.0-beta.6 crate used by DB MCP. Upstream licensing and notices
are in LICENSE.txt and NOTICE.txt.

SQLTools adds an optional login interrupt to Config. The driver registers
the current socket before TLS or Oracle negotiation, including on redirects.
Cancelling shuts down that socket and wakes descriptor retry delays. Redirects
also honor the configured TCP connection timeout. The interrupt holds a weak
reference to the transport's socket so cancellation targets the same Windows
handle as the pending read. Accepting the session clears that reference.

The cursor supports changing its fetch array size after the initial response.
SQLTools uses this for scalar worksheet results after delivering the first
batch. The setting belongs to the active cursor and affects subsequent
network reads.

Named execution supports committing on success in the same Oracle call.
The option applies to one execution for both new and cached statements.

Character LOB reads preserve a UTF-16 surrogate pair when an Oracle read
ends between its two code units.

Physical connection teardown gives rollback and logoff a shared deadline of
three seconds or the configured call timeout, whichever is shorter. It releases
the transport even when Oracle does not confirm the teardown.
