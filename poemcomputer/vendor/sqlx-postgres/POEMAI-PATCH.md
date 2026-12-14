# SQLx PostgreSQL compatibility backport

Source: sqlx-postgres 0.8.0, MIT OR Apache-2.0 (both license files retained).
Upstream: https://github.com/launchbadge/sqlx/tree/v0.8.0/sqlx-postgres

Local changes:
- Explicit unit decodes at previously never-type-dependent recv_expect calls; retain CommandComplete for the row-count response.
- Declare the existing _rt-tokio conditional feature and forward it to sqlx-core.
- Use UnboundedReceiver::try_recv instead of its deprecated try_next API.
- Remove the unused private Flush module/re-export (no protocol call uses it).

The backport avoids the SQLite ABI / cc constraints that prevent a standalone upgrade to SQLx 0.8.6. Remove after upgrading the database and parser dependency set together. No blanket warning suppression is used.
