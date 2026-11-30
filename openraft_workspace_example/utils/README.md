# Utils for examples

`declare_types.rs` declares types for a specific `RaftTypeConfig` implementation.

`append_reply.rs` provides the shared `AppendReply<C>` wire format used by the
HTTP, in-process, and libp2p examples. Like the upstream examples, it converts
OpenRaft's `AppendResult<C>` into a serializable response while preserving
accepted log IDs, higher votes, and conflict hints, including empty hints.
