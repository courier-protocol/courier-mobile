import CourierMobileCore
import Foundation
import Network

/// Runs the HTTP exchanges of the core.
protocol Transport: Sendable {
    /// One exchange, and the bytes that its connections received, with TLS. `metered` is false if the
    /// exchange must not use mobile data.
    func exchange(_ request: HttpRequest, metered: Bool) async -> (HttpResult, received: UInt64)
}

/// One TLS 1.3 connection for each exchange.
///
/// `URLSession` resolves the name itself, after any check of the app. The specification requires a
/// connection to a checked address (docs/design.md, Section 6.2). This transport resolves the name,
/// filters the addresses and connects to an address.
struct TLSTransport: Transport {
    let anchors: [SecCertificate]
    let addresses: [String: CourierGateway.FixedAddress]
    let allowPrivateAddresses: Bool

    init(_ configuration: CourierGateway.Configuration) {
        anchors = configuration.trustAnchors.compactMap {
            SecCertificateCreateWithData(nil, $0 as CFData)
        }
        addresses = configuration.addresses
        allowPrivateAddresses = configuration.allowPrivateAddresses
    }

    func exchange(_ request: HttpRequest, metered: Bool) async -> (HttpResult, received: UInt64) {
        await withCheckedContinuation { continuation in
            Exchange(request, metered: metered, transport: self) {
                continuation.resume(returning: ($0, $1))
            }
            .start()
        }
    }

    /// The addresses that the client can connect to. Blocks during the resolution.
    fileprivate func resolve(_ host: String) -> [NWEndpoint] {
        let fixed = addresses[host]
        guard let own = ownPrefixes(), let port = NWEndpoint.Port(rawValue: fixed?.port ?? 443)
        else { return [] }
        return allowedAddresses(
            resolved: fixed?.ips ?? lookUp(host),
            ownPrefixes: own,
            allowPrivate: allowPrivateAddresses
        ).compactMap { text in
            // Never a host name: the system would resolve it.
            let address: NWEndpoint.Host? =
                IPv4Address(text).map { .ipv4($0) } ?? IPv6Address(text).map { .ipv6($0) }
            return address.map { .hostPort(host: $0, port: port) }
        }
    }
}

/// One exchange. All members are used on `queue` only. The pending callbacks keep the object until
/// `finish`.
private final class Exchange: @unchecked Sendable {
    private let queue = DispatchQueue(label: "io.github.courier.mobile.exchange", qos: .utility)
    private let request: HttpRequest
    private let metered: Bool
    private let transport: TLSTransport
    private let meter: Meter
    private var completion: ((HttpResult, UInt64) -> Void)?
    private var endpoints: [NWEndpoint] = []
    private var connection: NWConnection?
    private var received = Data()

    init(
        _ request: HttpRequest, metered: Bool, transport: TLSTransport,
        completion: @escaping @Sendable (HttpResult, UInt64) -> Void
    ) {
        self.request = request
        self.metered = metered
        self.transport = transport
        self.completion = completion
        meter = Meter(limit: Int(request.maxReceivedBytes))
    }

    func start() {
        queue.asyncAfter(deadline: .now() + .milliseconds(Int(request.timeoutMs))) { [weak self] in
            guard let self else { return }
            // Before `ready` the request was not sent.
            self.finish(self.connection?.state == .ready ? .failed : .noConnection)
        }
        // `getaddrinfo` blocks and has no time limit of its own.
        DispatchQueue.global(qos: .utility).async {
            let endpoints = self.transport.resolve(self.request.host)
            self.queue.async {
                self.endpoints = endpoints
                self.connectToNext(otherwise: .noConnection)
            }
        }
    }

    private func finish(_ result: HttpResult) {
        guard let completion else { return }
        self.completion = nil
        close()
        completion(result, UInt64(meter.count))
    }

    private func close() {
        connection?.stateUpdateHandler = nil
        connection?.cancel()
        connection = nil
    }

    private func connectToNext(otherwise result: HttpResult) {
        close()
        guard completion != nil else { return }
        guard !endpoints.isEmpty else { return finish(result) }
        let connection = NWConnection(to: endpoints.removeFirst(), using: parameters())
        self.connection = connection
        connection.stateUpdateHandler = { [self, unowned connection] state in
            switch state {
            case .ready:
                send(connection)
            case _ where meter.isFull:
                finish(.noConnection)
            case .waiting(.tls), .failed(.tls):
                // The server answered, but it is not the right one.
                finish(.noConnection)
            case .waiting, .failed:
                // `waiting` would try again when the network changes. The core decides that.
                let offline = connection.currentPath?.status == .unsatisfied
                connectToNext(otherwise: offline ? .offline : .noConnection)
            default:
                break
            }
        }
        connection.start(queue: queue)
    }

    private func send(_ connection: NWConnection) {
        // A failure from here on is a failure after the request.
        connection.stateUpdateHandler = { [self] state in
            if case .failed = state { finish(.failed) }
        }
        connection.send(
            content: http1Encode(request: request),
            completion: .contentProcessed { [self] error in
                if error != nil { finish(.failed) }
            })
        receive(connection)
    }

    private func receive(_ connection: NWConnection) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) {
            [self] data, _, complete, error in
            received.append(data ?? Data())
            let decoded = http1Decode(
                received: received, closed: complete, maxBody: request.maxResponseBytes)
            if case .done(let result) = decoded {
                finish(result)
            } else if complete || error != nil {
                finish(.failed)
            } else if completion != nil {
                receive(connection)
            }
        }
    }

    private func parameters() -> NWParameters {
        let tls = NWProtocolTLS.Options()
        let options = tls.securityProtocolOptions
        let (host, anchors) = (request.host, transport.anchors)
        sec_protocol_options_set_min_tls_protocol_version(options, .TLSv13)
        sec_protocol_options_set_tls_server_name(options, host)
        sec_protocol_options_add_tls_application_protocol(options, "http/1.1")
        // A session ticket lets a server recognize the phone in another network.
        sec_protocol_options_set_tls_tickets_enabled(options, false)
        sec_protocol_options_set_tls_resumption_enabled(options, false)
        // The endpoint is an address, so the system does not know the name for the certificate.
        sec_protocol_options_set_verify_block(
            options,
            { _, trust, complete in
                complete(isTrusted(sec_trust_copy_ref(trust).takeRetainedValue(), host, anchors))
            }, queue)

        let tcp = NWProtocolTCP.Options()
        tcp.connectionTimeout = 10
        let parameters = NWParameters(tls: nil, tcp: tcp)
        // From top to bottom: TLS, the meter, TCP.
        parameters.defaultProtocolStack.applicationProtocols = [tls, WireMeter.options(meter)]
        // A proxy would resolve or connect on its own.
        parameters.preferNoProxies = true
        // The network can change between the decision of the core and the connection.
        parameters.prohibitExpensivePaths = !metered
        parameters.prohibitConstrainedPaths = !metered
        return parameters
    }
}

/// Bytes that the connections of one exchange received, and their limit.
private final class Meter: @unchecked Sendable {
    private let limit: Int
    private let lock = NSLock()
    private var received = 0

    init(limit: Int) { self.limit = limit }

    var count: Int { lock.withLock { received } }
    var isFull: Bool { count >= limit }

    /// Counts up to `wanted` bytes and returns how many of them the limit permits.
    func take(_ wanted: Int) -> Int {
        lock.withLock {
            let n = min(wanted, limit - received)
            received += n
            return n
        }
    }
}

/// Passes the bytes between TLS and TCP on and counts the received ones. A count above TLS would
/// miss the handshake and the padding, which a server can make as large as it wants.
private final class WireMeter: NWProtocolFramerImplementation {
    static let label = "courier-meter"
    static let definition = NWProtocolFramer.Definition(implementation: WireMeter.self)

    static func options(_ meter: Meter) -> NWProtocolFramer.Options {
        let options = NWProtocolFramer.Options(definition: definition)
        options["meter"] = meter
        return options
    }

    private let meter: Meter?

    init(framer: NWProtocolFramer.Instance) { meter = framer.options["meter"] as? Meter }

    func start(framer: NWProtocolFramer.Instance) -> NWProtocolFramer.StartResult { .ready }
    func stop(framer: NWProtocolFramer.Instance) -> Bool { true }
    func wakeup(framer: NWProtocolFramer.Instance) {}
    func cleanup(framer: NWProtocolFramer.Instance) {}

    func handleInput(framer: NWProtocolFramer.Instance) -> Int {
        while true {
            var available = 0
            var isComplete = false
            let parsed = framer.parseInput(minimumIncompleteLength: 1, maximumLength: 65_536) {
                available = $0?.count ?? 0
                isComplete = $1
                return 0
            }
            guard parsed, available > 0 || isComplete else { return 0 }
            let length = meter?.take(available) ?? 0
            guard length == available else {
                framer.markFailed(error: .posix(.EMSGSIZE))
                return 0
            }
            let message = NWProtocolFramer.Message(instance: framer)
            guard
                framer.deliverInputNoCopy(
                    length: length, message: message, isComplete: isComplete),
                length > 0
            else { return 0 }
        }
    }

    func handleOutput(
        framer: NWProtocolFramer.Instance, message: NWProtocolFramer.Message, messageLength: Int,
        isComplete: Bool
    ) {
        try? framer.writeOutputNoCopy(length: messageLength)
    }
}

private func isTrusted(_ trust: SecTrust, _ host: String, _ anchors: [SecCertificate]) -> Bool {
    let policy = SecPolicyCreateSSL(true, host as CFString)
    // A certificate can name addresses for further downloads. They would pass by the filter.
    guard SecTrustSetPolicies(trust, policy) == errSecSuccess,
        SecTrustSetNetworkFetchAllowed(trust, false) == errSecSuccess
    else { return false }
    if !anchors.isEmpty {
        // The anchors of the app and the trust store of the system.
        guard SecTrustSetAnchorCertificates(trust, anchors as CFArray) == errSecSuccess,
            SecTrustSetAnchorCertificatesOnly(trust, false) == errSecSuccess
        else { return false }
    }
    return SecTrustEvaluateWithError(trust, nil)
}

/// Address literals of `host`. Empty if the resolution fails.
private func lookUp(_ host: String) -> [String] {
    var hints = addrinfo()
    hints.ai_flags = AI_ADDRCONFIG
    hints.ai_socktype = SOCK_STREAM
    var list: UnsafeMutablePointer<addrinfo>?
    guard getaddrinfo(host, nil, &hints, &list) == 0 else { return [] }
    defer { freeaddrinfo(list) }
    return sequence(first: list, next: { $0?.pointee.ai_next }).compactMap {
        $0?.pointee.ai_addr.flatMap { addressBytes($0) }.flatMap(addressText)
    }
}

/// Address and prefix length of every interface of the phone. `nil` if the list is not available.
func ownPrefixes() -> [String]? {
    var list: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&list) == 0 else { return nil }
    defer { freeifaddrs(list) }
    return sequence(first: list, next: { $0?.pointee.ifa_next }).compactMap { entry in
        guard let entry = entry?.pointee, let address = entry.ifa_addr,
            let bytes = addressBytes(address), let text = addressText(bytes)
        else { return nil }
        // The family of a netmask is not always set. It has the family of the address.
        let mask = entry.ifa_netmask.flatMap {
            addressBytes($0, family: Int32(address.pointee.sa_family))
        }
        let length = mask?.reduce(0) { $0 + $1.nonzeroBitCount } ?? bytes.count * 8
        return "\(text)/\(length)"
    }
}

private func addressBytes(_ address: UnsafeMutablePointer<sockaddr>, family: Int32? = nil)
    -> [UInt8]?
{
    let raw = UnsafeRawPointer(address)
    let range: Range<Int>
    switch family ?? Int32(address.pointee.sa_family) {
    case AF_INET: range = 4..<8
    case AF_INET6: range = 8..<24
    default: return nil
    }
    // A netmask can be shorter than its type. The missing bytes are zero.
    let length = Int(address.pointee.sa_len)
    return range.map { $0 < length ? raw.load(fromByteOffset: $0, as: UInt8.self) : 0 }
}

private func addressText(_ bytes: [UInt8]) -> String? {
    var text = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
    let family = bytes.count == 4 ? AF_INET : AF_INET6
    guard inet_ntop(family, bytes, &text, socklen_t(text.count)) != nil else { return nil }
    return String(decoding: text.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self)
}
