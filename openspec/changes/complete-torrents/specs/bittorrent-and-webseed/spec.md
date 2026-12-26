## MODIFIED Requirements

### Requirement: BEP-27 Private Torrent Enforcement and Default Stop-Seeding
When `info.private == Some(1)`, the engine MUST unconditionally disable DHT, PEX, and LSD. The default `seed_ratio` MUST be `0.0`: the engine then MUST NOT send a single piece block, neither during the download nor after it, unless the user explicitly opts in to a higher ratio.

#### Scenario: Private torrent disables DHT, PEX, and LSD
- **WHEN** a torrent carrying `info.private = 1` is loaded while global DHT is enabled
- **THEN** DHT, PEX, and LSD remain strictly disabled for that torrent and peers are discovered solely via its declared tracker(s)

#### Scenario: Completed torrent stops seeding by default
- **WHEN** a torrent reaches 100% completion with default settings (`seed_ratio = 0.0`)
- **THEN** no byte was uploaded and the torrent transitions to `Completed`

## ADDED Requirements

### Requirement: Lasting Peer Connections
The engine SHALL keep one connection per peer and use it for many pieces. It MUST ask a peer only for pieces that the peer has announced, SHALL keep several block requests in flight, and SHALL prefer pieces that few peers have. Every length and index from a peer MUST be checked before memory is allocated for it. A peer that delivers a wrong piece MUST NOT be used again.

#### Scenario: Many pieces over one connection
- **WHEN** a single peer has all pieces
- **THEN** the download completes over one connection

#### Scenario: Peers with different pieces
- **WHEN** no peer has everything, but all together do
- **THEN** each piece is asked for only from peers that have it, and the download completes

#### Scenario: Peers come later
- **WHEN** no peer is reachable at first, and a tracker names one at its next interval
- **THEN** the download waits and then completes, without the user

### Requirement: Magnet Links
The engine SHALL fetch the `info` dictionary of a magnet link over BEP 9 from peers that trackers, `x.pe` addresses or the DHT name. It MUST accept it only when its SHA-1 is the hash of the link. After that the download MUST behave like one from a `.torrent` file.

#### Scenario: Details from a peer
- **WHEN** a magnet link names a tracker that knows one complete peer
- **THEN** the details are fetched from it, checked, and the download completes

#### Scenario: Wrong details
- **WHEN** a peer sends an `info` dictionary with another hash
- **THEN** it is thrown away, the peer is not asked again, and no file is created

### Requirement: Read-Only DHT Client
The engine SHALL be able to find peers through the distributed table of BEP 5, only with questions of its own. It MUST mark them as read-only (BEP 43) and MUST NOT answer questions of others. It MUST stay off for private torrents, with a proxy, with an armed kill switch, and when the user switched it off.

#### Scenario: Peers without a tracker
- **WHEN** a magnet link has no tracker and the table knows a peer
- **THEN** the peer is found and the download completes

#### Scenario: Proxy
- **WHEN** a proxy is set
- **THEN** no UDP packet is sent, and peers are dialled only through the proxy

### Requirement: Sharing up to a Ratio
With a `seed_ratio` above zero the engine SHALL upload to interested peers during the download and after it, until the uploaded bytes reach the ratio times the size of the selected files. It MUST serve only pieces whose hash was right, MUST respect the speed limit, and MUST NOT open a listening port.

#### Scenario: Ratio reached
- **WHEN** a download with the ratio `1.0` is complete and a peer asks for everything
- **THEN** the engine sends blocks until the ratio is reached and then ends the sharing

#### Scenario: File changed after the download
- **WHEN** a finished file is changed or removed while it is shared
- **THEN** no wrong block is sent, and the sharing ends
