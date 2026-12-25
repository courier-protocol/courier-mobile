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

    private fun get(host: String = NAME, path: String = PATH, max: UInt = 4096u) =
        HttpRequest(
            host,
            HttpMethod.GET,
            path,
            listOf(Header("Accept", "text/plain")),
            byteArrayOf(),
            max,
            10_000u,
        )

    private fun exchange(
        mode: ServerMode = ServerMode.COURIER,
        certificate: String = NAME,
        trusted: Boolean = true,
        allowPrivate: Boolean = true,
        online: Boolean = true,
        request: HttpRequest = get(),
    ): HttpResult {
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
        val result = CompletableFuture<HttpResult>()
        transport.exchange(request) { result.complete(it) }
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
        transport.exchange(get()) { result.complete(it) }
        assertIs<HttpResult.Response>(result.get(20, TimeUnit.SECONDS))
    }

    @Test
    fun aLargeBodyFails() {
        assertEquals(HttpResult.Failed, exchange(mode = ServerMode.LARGE_BODY))
    }
}
