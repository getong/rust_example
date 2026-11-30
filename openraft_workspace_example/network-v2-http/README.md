# HTTP RaftNetworkV2 Example

This crate is a small HTTP implementation of OpenRaft's `RaftNetworkV2` API.
It uses `reqwest` for outbound Raft RPCs, a standalone Hyper server for inbound
Raft RPCs, and JSON for serialization.

It only handles node-to-node Raft traffic. Application APIs and management APIs
belong in the example application server.

Append responses use `AppendReply<C>`, shared from `utils/append_reply.rs`, to
serialize OpenRaft's `AppendResult<C>` without a legacy adapter. Both the
standalone server and application-provided `/append` handlers send this format;
the client converts it directly back into `AppendResult<C>`.

The response preserves conflict hints and the follower's accepted log ID. Its
wire format differs from the previous `AppendEntriesResponse` encoding, so all
communicating nodes must use the new format together.
