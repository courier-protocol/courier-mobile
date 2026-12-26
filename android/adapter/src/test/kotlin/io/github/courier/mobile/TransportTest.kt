@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.Header
import io.github.courier.mobile.core.HttpMethod
import io.github.courier.mobile.core.HttpRequest
import io.github.courier.mobile.core.HttpResult
import io.github.courier.mobile.testkit.ServerMode
import io.github.courier.mobile.testkit.SimServer
import io.github.courier.mobile.testkit.TlsServer
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertTrue
import okhttp3.Interceptor

private const val NAME = "iot.example.com"
// The server of the test kit answers an unknown path with 404. That is a complete exchange. The
// paths of the protocol are in the core, and `GatewayTest.messageThroughHttps` uses them.
private const val PATH = "/any"

/** The HTTPS client against the server of the test kit on the loopback interface. */
class TransportTest {
    private val courier = SimServer(NAME, 1uL)
    private val transports = mutableListOf<OkHttpTransport>()
    private val servers = mutableListOf<TlsServer>()
    private val headers = mutableListOf<Set<String>>()

    @AfterTest
    fun end() {
        transports.forEach { it.close() }
        servers.forEach { it.close() }
    }

    private fun get(host: String = NAME, path: String = PATH, max: UInt = 4096u, maxReceived: UInt = 38_144u) =
        HttpRequest(
            host,
            HttpMethod.GET,
            path,
            listOf(Header("Accept", "text/plain")),
            byteArrayOf(),
            max,
            maxReceived,
            10_000u,
        )

    private fun exchange(
        mode: ServerMode = ServerMode.COURIER,
        certificate: String = NAME,
        trusted: Boolean = true,
        allowPrivate: Boolean = true,
        online: Boolean = true,
        request: HttpRequest = get(),
    ): HttpResult = measured(mode, certificate, trusted, allowPrivate, online, request).first

    /** The result and the received bytes. */
    private fun measured(
        mode: ServerMode = ServerMode.COURIER,
        certificate: String = NAME,
        trusted: Boolean = true,
        allowPrivate: Boolean = true,
        online: Boolean = true,
        request: HttpRequest = get(),
    ): Pair<HttpResult, Long> {
        val server = TlsServer(courier, certificate, mode).also(servers::add)
        val configuration = Configuration(
            additionalTrustAnchors = if (trusted) listOf(server.caCertificate()) else emptyList(),
            fixedAddresses = mapOf(NAME to FixedAddress("127.0.0.1", server.port().toInt())),
            allowPrivateAddresses = allowPrivate,
        )
        val observer = Interceptor {
            headers.add(it.request().headers.names())
            it.proceed(it.request())
        }
        // The loopback interface counts as an own network, so the test gives no own prefix.
        val transport = OkHttpTransport(configuration, { online }, { emptyList() }, observer)
        transports.add(transport)
        val result = CompletableFuture<Pair<HttpResult, Long>>()
        transport.exchange(request) { r, received -> result.complete(r to received.toLong()) }
        return result.get(20, TimeUnit.SECONDS)
    }

    @Test
    fun aCompleteExchange() {
        val result = assertIs<HttpResult.Response>(exchange())
        assertEquals(404u.toUShort(), result.status)
        // Nothing but what the request and HTTP need (rule 6 of Section 3.10).
        assertTrue(headers.single().all { it in setOf("Accept", "Host", "Connection") }, "$headers")
    }

    @Test
    fun refusedBeforeARequest() {
        assertEquals(HttpResult.NoConnection, exchange(certificate = "other.example.com"))
        assertEquals(HttpResult.NoConnection, exchange(trusted = false))
        assertEquals(HttpResult.NoConnection, exchange(mode = ServerMode.TLS12))
        assertEquals(HttpResult.NoConnection, exchange(allowPrivate = false))
        assertEquals(HttpResult.Offline, exchange(trusted = false, online = false))
        assertEquals(emptyList<Set<String>>(), headers)
    }

    @Test
    fun anAddressIsNoServerName() {
        // OkHttp would connect to it without the address filter.
        for (host in listOf("127.0.0.1", "::1", "[::1]", "2130706433")) {
            assertEquals(HttpResult.NoConnection, exchange(request = get(host = host)), host)
        }
        assertEquals(emptyList<Set<String>>(), headers)
    }

    @Test
    fun aRedirectIsAResponse() {
        val result = assertIs<HttpResult.Response>(exchange(mode = ServerMode.REDIRECT))
        assertEquals(302u.toUShort(), result.status)
        assertEquals(1, headers.size)
    }

    @Test
    fun anotherNetworkStartsNewConnections() {
        assertIs<HttpResult.Response>(exchange())
        val transport = transports.single()
        transport.networkChanged()
        val result = CompletableFuture<HttpResult>()
        transport.exchange(get()) { r, _ -> result.complete(r) }
        assertIs<HttpResult.Response>(result.get(20, TimeUnit.SECONDS))
    }

    /**
     * The transport counts the bytes below TLS and stops at the limit. The answers are small or
     * have no end for a count above TLS.
     */
    @Test
    fun theLimitCountsAllBytesOfTheConnection() {
        val max = get().maxReceivedBytes.toLong()
        val (normal, few) = measured()
        assertIs<HttpResult.Response>(normal)
        assertTrue(few in 800..4000, "$few")
        for ((mode, expected) in listOf(
            ServerMode.SMALL_RECORDS to HttpResult.Failed,
            ServerMode.ENDLESS_INTERIM to HttpResult.Failed,
            ServerMode.LARGE_HANDSHAKE to HttpResult.NoConnection,
        )) {
            val (result, received) = measured(mode = mode)
            assertEquals(expected, result, "$mode")
            assertTrue(received in 16_000..max, "$mode: $received")
        }
        // With a higher limit the bytes of all records count.
        val large = get(maxReceived = 1u shl 20)
        val (result, received) = measured(mode = ServerMode.SMALL_RECORDS, request = large)
        assertEquals(200u.toUShort(), assertIs<HttpResult.Response>(result).status)
        assertTrue(received > 80_000, "$received")
    }

    @Test
    fun aLargeBodyFails() {
        assertEquals(HttpResult.Failed, exchange(mode = ServerMode.LARGE_BODY))
    }
}
