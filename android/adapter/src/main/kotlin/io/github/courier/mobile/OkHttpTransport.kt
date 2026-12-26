@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.HttpMethod
import io.github.courier.mobile.core.HttpRequest
import io.github.courier.mobile.core.HttpResult
import io.github.courier.mobile.core.allowedAddresses
import java.io.IOException
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.Proxy
import java.net.SocketException
import java.net.UnknownHostException
import java.security.KeyStore
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.TrustManagerFactory
import javax.net.ssl.X509TrustManager
import okhttp3.Call
import okhttp3.Callback
import okhttp3.ConnectionPool
import okhttp3.ConnectionSpec
import okhttp3.Dns
import okhttp3.EventListener
import okhttp3.HttpUrl
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.TlsVersion

/** The addresses of all own interfaces as "address/length", or `null` if they cannot be read. */
@CourierPlatformApi
public fun interfacePrefixes(): List<String>? = try {
    NetworkInterface.getNetworkInterfaces()?.toList()?.flatMap { card ->
        card.interfaceAddresses.mapNotNull { a ->
            a.address?.hostAddress?.let { "$it/${a.networkPrefixLength}" }
        }
    }
} catch (_: SocketException) {
    null
}

/**
 * HTTPS with the rules of spec 6 and 6.1: TLS 1.3, no redirect, no cookie, no cache, no proxy,
 * and a connection only to an address that passed the filter of the core.
 */
@CourierPlatformApi
public class OkHttpTransport(
    private val configuration: Configuration,
    private val online: () -> Boolean,
    private val ownPrefixes: () -> List<String>? = ::interfacePrefixes,
    /** Sees each request as it goes out. For tests. */
    private val observer: Interceptor? = null,
) : Transport {
    private val trust: X509TrustManager = trustManager(configuration.additionalTrustAnchors)

    @Volatile
    private var client: OkHttpClient = newClient()

    private val dns = object : Dns {
        override fun lookup(hostname: String): List<InetAddress> {
            val resolved = configuration.fixedAddresses[hostname]?.let { listOf(it.address) }
                ?: Dns.SYSTEM.lookup(hostname).mapNotNull { it.hostAddress }
            val own = ownPrefixes() ?: throw UnknownHostException("own addresses are not known")
            val allowed = allowedAddresses(resolved, own, configuration.allowPrivateAddresses)
            if (allowed.isEmpty()) throw UnknownHostException("no permitted address")
            // These are address literals: there is no second resolution.
            return allowed.map(InetAddress::getByName)
        }
    }

    private fun newClient(): OkHttpClient {
        // A context of its own has a session cache of its own.
        val tls = SSLContext.getInstance("TLS")
        tls.init(null, arrayOf(trust), null)
        val spec = ConnectionSpec.Builder(ConnectionSpec.RESTRICTED_TLS)
            .tlsVersions(TlsVersion.TLS_1_3)
            .build()
        return OkHttpClient.Builder()
            .sslSocketFactory(tls.socketFactory, trust)
            .connectionSpecs(listOf(spec))
            // One connection for each exchange, so its bytes belong to this exchange.
            .protocols(listOf(Protocol.HTTP_1_1))
            .connectionPool(ConnectionPool(0, 1, TimeUnit.SECONDS))
            .proxy(Proxy.NO_PROXY)
            .followRedirects(false)
            .followSslRedirects(false)
            // The limit for the whole call applies.
            .connectTimeout(0, TimeUnit.MILLISECONDS)
            .readTimeout(0, TimeUnit.MILLISECONDS)
            .writeTimeout(0, TimeUnit.MILLISECONDS)
            .addNetworkInterceptor(::plain)
            .apply { observer?.let { addNetworkInterceptor(it) } }
            .build()
    }

    /** Removes the headers that OkHttp adds (docs/design.md, Section 3.10, rule 6). */
    private fun plain(chain: Interceptor.Chain): Response {
        val request = chain.request().newBuilder()
            .removeHeader("User-Agent")
            .removeHeader("Accept-Encoding")
            .build()
        val response = chain.proceed(request)
        // OkHttp would repeat the request at once for "Retry-After: 0".
        return if (response.header("Retry-After") == "0") {
            response.newBuilder().header("Retry-After", "1").build()
        } else {
            response
        }
    }

    override fun exchange(request: HttpRequest, done: (HttpResult, ULong) -> Unit) {
        val address = url(request)
        if (address == null) {
            done(HttpResult.NoConnection, 0uL)
            return
        }
        val meter = Meter(request.maxReceivedBytes.toLong())
        var sent = false
        val call = try {
            val body = when (request.method) {
                HttpMethod.GET -> null
                HttpMethod.POST -> request.body.toRequestBody()
            }
            val builder = Request.Builder()
                .url(address)
                .method(if (body == null) "GET" else "POST", body)
            request.headers.forEach { builder.addHeader(it.name, it.value) }
            client.newBuilder()
                .callTimeout(request.timeoutMs.toLong().coerceAtLeast(1), TimeUnit.MILLISECONDS)
                .eventListener(object : EventListener() {
                    override fun requestHeadersStart(call: Call) {
                        sent = true
                    }
                })
                .socketFactory(MeteredSocketFactory(meter))
                .dns(dns)
                .build()
                .newCall(builder.build())
        } catch (_: IllegalArgumentException) {
            done(HttpResult.NoConnection, 0uL)
            return
        }
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) {
                done(
                    when {
                        sent -> HttpResult.Failed
                        !online() -> HttpResult.Offline
                        else -> HttpResult.NoConnection
                    },
                    meter.count.toULong(),
                )
            }

            override fun onResponse(call: Call, response: Response) {
                val result = read(response, request.maxResponseBytes.toLong())
                // At the limit the connection ended. A body without a length then looks complete.
                done(if (meter.isFull) HttpResult.Failed else result, meter.count.toULong())
            }
        })
    }

    private fun url(request: HttpRequest): HttpUrl? {
        // OkHttp connects to an address literal without a call of `Dns`, so the filter would not
        // run. A server name is never an address.
        if (request.host.contains(':') || request.host.all { it.isDigit() || it == '.' }) return null
        return try {
            HttpUrl.Builder()
                .scheme("https")
                .host(request.host)
                .port(configuration.fixedAddresses[request.host]?.port ?: 443)
                .encodedPath(request.path)
                .build()
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    private fun read(response: Response, max: Long): HttpResult = try {
        response.use {
            val source = it.body.source()
            if (source.request(max + 1)) {
                HttpResult.Failed
            } else {
                HttpResult.Response(
                    it.code.toUShort(),
                    it.header("Content-Type"),
                    it.header("Retry-After"),
                    source.readByteArray(),
                )
            }
        }
    } catch (_: IOException) {
        HttpResult.Failed
    }

    override fun networkChanged() {
        val old = client
        client = newClient()
        old.connectionPool.evictAll()
    }

    override fun close() {
        client.dispatcher.cancelAll()
        client.dispatcher.executorService.shutdown()
        client.connectionPool.evictAll()
    }

    private fun trustManager(additional: List<ByteArray>): X509TrustManager {
        fun of(store: KeyStore?): X509TrustManager {
            val factory = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm())
            factory.init(store)
            return factory.trustManagers.filterIsInstance<X509TrustManager>().first()
        }
        val platform = of(null)
        if (additional.isEmpty()) return platform
        val certificates = CertificateFactory.getInstance("X.509")
        val store = KeyStore.getInstance(KeyStore.getDefaultType())
        store.load(null, null)
        val extra = additional.map {
            certificates.generateCertificate(it.inputStream()) as X509Certificate
        }
        (platform.acceptedIssuers.toList() + extra).forEachIndexed { i, c ->
            store.setCertificateEntry("$i", c)
        }
        return of(store)
    }
}
