# Peer pairing shared vectors

## Compact pairing link

The product link is `meerkat://pair#<uppercase RFC 4648 Base32 without padding>`.
Its fragment decodes to these fields, in order.

| Field | Size |
|---|---|
| Iroh EndpointId | 32 bytes |
| SHA-256 of the canonical identity-binding signature input | 32 bytes |
| Random single-use invitation | 16 bytes |
| Route records | variable, until the end of the payload |

Each route record is a canonical unsigned LEB128 value
`(authority_byte_length << 1) | tag`, followed by the ASCII authority.
Tag 0 is the canonical authority of an HTTPS root relay URL, without the
`https://` prefix or trailing slash. The default port is omitted.
Tag 1 is a direct address with an explicit UDP port. Both tags bracket IPv6
addresses in the authority. At least one route is required. A Host with a relay
includes its configured relay addresses and lets Iroh attempt a direct path.
A Host without a relay includes direct routes.

The decoder rejects queries, noncanonical Base32 or route encodings, duplicate
routes, and links above 12 KiB. The decoded payload has an 8192-byte bound.
The browser validation landing page clears the fragment before asynchronous work
and checks its expected HTTPS origin. Logs and errors omit invitations.

The client uses the QR or authenticated export as the source of the endpoint
and binding commitment. It connects to the pinned EndpointId, checks the
`PeerChallenge` signature and hashes its canonical binding transcript (excluding
the signature). The client sends the invitation only when the digest matches
and any existing Host pin and revision checks pass. The Host enforces expiry
and consumes the invitation once, and the authenticated welcome supplies the
display name and granted role.

[compact-pairing.json](compact-pairing.json) contains shared Rust, Swift and
browser vectors. Synthetic invitations and signatures are public test data.

## Persisted public records

[pairing.json](pairing.json) contains strict JSON record and binding-update
vectors and synthetic signed-binding inputs. Its JSON invitation cases are
fixture inputs only. Public records use exactly `v`, `binding`,
`minimumRevision`, `addresses`, and `relays`. The signed binding contains
`hostId`, `publicKey`, `endpointId`, `revision`, and `signature`.
Addresses have exactly `host` and `port`. Unknown and duplicate keys at every
object level are errors. JSON integer fields reject floating point representations.

`revision` and `minimumRevision` are canonical nonzero decimal UInt64 strings.
The minimum revision equals the stored signed revision. Updates preserve the
pinned HostId and P-256 key, never lower revision, and can change EndpointId
only at a strictly newer revision.

The public key is 65-byte uncompressed SEC1 P-256, the EndpointId is 32 bytes,
and the P1363 ECDSA signature is 64 bytes. JSON represents these fields in
canonical unpadded Base64URL. HostId is nonempty and at most 1024 UTF-8 bytes.

At most eight typed addresses are allowed. Host is at most 253 ASCII bytes.
Unbracketed IP literals normalize to canonical IP text. DNS labels are ASCII
letters/digits/hyphens, at most 63 bytes each, and have no leading/trailing hyphen;
DNS normalizes to lowercase with one terminal dot removed. Invalid all-numeric
IP-like names, bracketed IPv6, scopes, empty labels, schemes, credentials, paths,
queries, and whitespace are rejected. Duplicate addresses compare the normalized
host plus the separate explicit integer port (1 through 65535). In particular,
explicit port 443 survives both JSON and system DNS resolution.

At most four relay URLs are allowed, each at most 512 input bytes. They are HTTPS
root URLs without credentials, query, fragment, whitespace, or backslashes; raw
non-root paths are rejected before URL path normalization. URL normalization is
used to detect duplicates, including hostname case and default HTTPS port.

The Rust pairing entry points are
`meerkat_client::pairing_link::PairingCode::{new,parse,to_link}`.
`PeerHostRecord::from_verified_binding` builds the saved public record after
the handshake. `PeerHostRecord::from_json` and its serde implementation
restore previously trusted local storage and bound the public record size.

Rust typed candidate APIs are `DirectAddress::new(host, port)`,
`PeerCandidates { endpoint_id, addresses, relay_urls }`,
`resolve_candidates(&candidates, deadline, &cancel)`, and
`Endpoint::connect_candidates(&candidates, &cancel)`. The EndpointId is preserved
through resolution and passed to QUIC unchanged. Every call builds a fresh
system-only DNS resolver with fallback disabled. There are at most four concurrent
hostname lookups, eight input names, and 32 resulting sockets; fixed numeric
addresses are retained first. The DNS stage is at most two seconds. Viable numeric
or explicit relay routes survive individual DNS failures and timeouts. An early
resolved A/AAAA address is retained even if the other family stalls. DNS and
QUIC share one absolute 20-second deadline; dial does not restart the timer.

`Error::Resolving` means direct hints were present but DNS produced no viable
route before its stage deadline. `Error::NoRoute` means there were no route hints.
`Error::Timeout` means the overall deadline expired (during DNS or QUIC), and
`Error::Cancelled` means the owning generation was cancelled. Other QUIC failures
remain `Error::Transport`. A relay proceeds after at most the DNS stage budget.
The owner supplies a fresh cancellation token for each connection generation;
cancellation/drop removes all lookup and dial futures, with no detached callback
that could publish a result into a later generation. Product route state and
worker/UI generation integration are separate deliveries.
