import CourierMobileCore
import CourierMobileTestKit
import Foundation
import Network
import Testing

@testable import CourierMobile

/// `Network.framework` against an HTTPS server on the loopback interface.
struct TransportTests {
    private let request = HttpRequest(
        host: serverName, method: .get, path: "/", headers: [], body: Data(),
        maxResponseBytes: 4096, timeoutMs: 10_000)

    private func server(_ mode: ServerMode = .courier, certificate: String = serverName)
        -> TlsServer
    {
        TlsServer(
            server: SimServer(name: serverName, seed: 1), certificateName: certificate, mode: mode)
    }

    private func transport(
        port: UInt16, ips: [String] = ["127.0.0.1"], anchors: [Data] = [], allowPrivate: Bool = true
    ) -> TLSTransport {
        var c = CourierGateway.Configuration()
        c.trustAnchors = anchors
        c.addresses = [serverName: .init(ips: ips, port: port)]
        c.allowPrivateAddresses = allowPrivate
        return TLSTransport(c)
    }

    private func status(_ result: HttpResult) -> UInt16? {
        if case .response(let status, _, _, _) = result { status } else { nil }
    }

    @Test func responses() async {
        let s = server()
        let good = transport(port: s.port(), anchors: [s.caCertificate()])
        #expect(status(await good.exchange(request, metered: true)) == 404)
        // The transport does not follow a redirect.
        let redirect = server(.redirect)
        let t = transport(port: redirect.port(), anchors: [redirect.caCertificate()])
        #expect(status(await t.exchange(request, metered: false)) == 302)
    }

    /// The device, the radio with its fake, the core and the real transport.
    @Test func completeWay() async throws {
        let setup = Setup()
        let s = TlsServer(server: setup.server, certificateName: serverName, mode: .courier)
        let t = transport(port: s.port(), anchors: [s.caCertificate()])
        let gateway = setup.gateway(transport: t)
        setup.send("tls")
        gateway.setLimits { $0.enabled = true }
        try await wait("no response") { setup.hasResponse(to: "tls") }
        #expect(setup.server.received() == [Data("tls".utf8)])
    }

    @Test func wrongServers() async {
        let name = server(certificate: "other.example.com")
        #expect(
            await transport(port: name.port(), anchors: [name.caCertificate()])
                .exchange(request, metered: true) == .noConnection)
        let ca = server()
        #expect(
            await transport(port: ca.port()).exchange(request, metered: true) == .noConnection)
        #expect(
            await transport(port: ca.port(), anchors: [name.caCertificate()])
                .exchange(request, metered: true) == .noConnection)
        let old = server(.tls12)
        #expect(
            await transport(port: old.port(), anchors: [old.caCertificate()])
                .exchange(request, metered: true) == .noConnection)
    }

    @Test func largeBody() async {
        let s = server(.largeBody)
        let t = transport(port: s.port(), anchors: [s.caCertificate()])
        #expect(await t.exchange(request, metered: true) == .failed)
    }

    @Test func addresses() async {
        let s = server()
        let ca = [s.caCertificate()]
        // The filter refuses a loopback address, fixed or resolved, and a text that is no address.
        #expect(
            await transport(port: s.port(), anchors: ca, allowPrivate: false)
                .exchange(request, metered: true) == .noConnection)
        #expect(
            await transport(port: s.port(), ips: ["localhost"], anchors: ca)
                .exchange(request, metered: true) == .noConnection)
        var local = request
        local.host = "localhost"
        #expect(
            await transport(port: s.port(), anchors: ca, allowPrivate: false)
                .exchange(local, metered: true) == .noConnection)
        // The server does not listen on IPv6. The second address is used.
        #expect(
            status(
                await transport(port: s.port(), ips: ["::1", "127.0.0.1"], anchors: ca)
                    .exchange(request, metered: true)) == 404)
        let own = ownPrefixes()
        #expect(own?.contains("127.0.0.1/8") == true && own?.contains("::1/128") == true)
    }

    /// The first bytes of the client contain the server name. The endpoint is an address. A server
    /// that does not answer does not hold the exchange.
    @Test func serverNameAndTimeLimit() async throws {
        let silent = try SilentServer()
        try await wait("no port") { silent.port != nil }
        var short = request
        short.timeoutMs = 2000
        let start = ContinuousClock.now
        let t = transport(port: try #require(silent.port))
        #expect(await t.exchange(short, metered: true) == .noConnection)
        #expect(ContinuousClock.now - start < .seconds(8))
        #expect(silent.received.range(of: Data(serverName.utf8)) != nil)
    }
}

/// Accepts connections and never answers.
private final class SilentServer: @unchecked Sendable {
    private let listener: NWListener
    private let lock = NSLock()
    private var data = Data()
    private var connections: [NWConnection] = []
    var received: Data { lock.withLock { data } }
    var port: UInt16? { listener.port.flatMap { $0.rawValue == 0 ? nil : $0.rawValue } }

    init() throws {
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
        listener = try NWListener(using: parameters)
        listener.newConnectionHandler = { [weak self] c in
            guard let self else { return }
            self.lock.withLock { self.connections.append(c) }
            c.start(queue: .global())
            self.read(c)
        }
        listener.start(queue: .global())
    }
    /// The first message of the client can arrive in parts.
    private func read(_ c: NWConnection) {
        c.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { [weak self] d, _, _, _ in
            guard let self, let d else { return }
            self.lock.withLock { self.data += d }
            self.read(c)
        }
    }
    deinit { listener.cancel() }
}
