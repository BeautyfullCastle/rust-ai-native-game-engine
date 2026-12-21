# Native WebTransport client

`Endpoint::connect_wt("https://relay.example:443/relay?room=1", QuicTrust::WebPki, config)`
connects asynchronously using HTTP/3 WebTransport. Poll the normal transport events.
The existing QUIC server must enable `webtransport`; plain QUIC endpoints reject WT.
No browser, additional server, or alternate relay protocol is needed.

Relay clients use `TransportKind::Wt`. Samples accept `--transport wt --connect
https://relay.example:443/relay` and default to public WebPKI roots. Use `--ca-cert
ca.pem` for an explicit CA. Certificate chain, validity and URL hostname are always
verified. Fingerprint-only and insecure trust are rejected. WT does not support
`--server-name`: use the certificate hostname in the URL. WSS/QUIC retain their
existing trust and name-override policies.

Reliable messages use one framed bidirectional stream; unreliable messages use
actual WebTransport datagrams. Payloads above the current datagram limit use the
stream with their unreliable tag when `datagram_fallback` is enabled; otherwise
`send` returns `TooLarge`. The message-size ceiling still applies. WT outgoing
stream and datagram queues share the configured byte budget (empty messages cost
one byte), return `Backpressure` when full, and refuse sends after local close.
Incoming reliable events apply backpressure; excess datagrams may be dropped.
Stats, event ordering, graceful-close and bounded endpoint-drop follow `Endpoint`.

One cumulative connection deadline includes DNS, QUIC/TLS, HTTP/3 CONNECT, stream
opening and hello (five seconds by default). It is not restarted at phase boundaries.
The existing `ConnectFailed` diagnostic appends one fixed current-operation label:
`session_connect`, `open_bi`, `initialize_bi`, or `hello_write`, for both timeout and
non-timeout setup failures. The eight possible messages are at most 80 bytes and
omit URL/host/path/query, reflected peer errors, credentials and payloads.
`session_connect` covers the dependency's entire session connection operation;
it cannot distinguish QUIC/TLS from HTTP/3 SETTINGS/CONNECT or establish a root
cause. The two stream labels distinguish obtaining the opening future from
initializing the WebTransport stream; `hello_write` is the Orrery HELLO write.
This diagnostic does not retry, extend a deadline or change connection events.
The client uses pinned `wtransport 0.7.2` with only `ring` and QUIC-access support;
no new transport feature gate is needed in the existing native-only net crate.
The client socket binds dual-stack `[::]:0` and falls back to `0.0.0.0:0` when the
host has no kernel IPv6 (`EAFNOSUPPORT`); an IPv6-only target then fails in
`session_connect`.

Focused verification: `cargo test -p orr_net --test wt_client`, existing QUIC/WS/WSS
transport tests, and `cargo test -p orr_server --test net_e2e two_clients_over_native_wt`.
The latter runs two actual clients through Playing and checks agreeing checksums,
zero decode errors and zero desyncs.
