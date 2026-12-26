package io.github.courier.mobile

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketAddress
import java.util.concurrent.atomic.AtomicLong
import javax.net.SocketFactory
import kotlin.concurrent.thread

/** Bytes that the connections of one exchange received, and their limit. */
internal class Meter(private val limit: Long) {
    private val received = AtomicLong()

    val count: Long
        get() = received.get()
    val isFull: Boolean
        get() = count >= limit

    /** Counts up to `wanted` bytes. Returns how many of them the limit permits. */
    fun take(wanted: Int): Int {
        val before = received.getAndUpdate { minOf(limit, it + wanted) }
        return minOf(limit - before, wanted.toLong()).toInt()
    }
}

/**
 * A socket that counts what the network delivers, below TLS, and stops at the limit. A count above
 * TLS would miss the handshake and the padding, which a server can make as large as it wants.
 *
 * The bytes go through a connection on the loopback interface. The TLS code of Android may read
 * from the file descriptor of a socket directly, so a counter in `getInputStream` would not see
 * them. TLS stays between OkHttp and the server.
 */
internal class MeteredSocket(private val meter: Meter) : Socket() {
    private val remote = Socket()

    override fun connect(endpoint: SocketAddress, timeout: Int) {
        remote.connect(endpoint, timeout)
        try {
            relay(accept())
        } catch (e: IOException) {
            close()
            throw e
        }
    }

    /** Connects this socket on the loopback interface and returns the other end. */
    private fun accept(): Socket =
        ServerSocket(0, 1, InetAddress.getLoopbackAddress()).use { server ->
            server.soTimeout = ACCEPT_MS
            super.connect(server.localSocketAddress, ACCEPT_MS)
            var end = server.accept()
            // Another program can connect to the port first.
            while (end.port != localPort) {
                end.close()
                end = server.accept()
            }
            end
        }

    private fun relay(end: Socket) {
        remote.tcpNoDelay = true
        end.tcpNoDelay = true
        pump(end, remote.getInputStream(), end.getOutputStream(), meter::take)
        pump(end, end.getInputStream(), remote.getOutputStream()) { it }
    }

    /** Both directions end together: an HTTP client closes the connection at the end only. */
    private fun pump(end: Socket, from: InputStream, to: OutputStream, permit: (Int) -> Int) {
        thread(isDaemon = true, name = "courier-connection") {
            try {
                val buffer = ByteArray(BUFFER)
                while (true) {
                    val n = from.read(buffer)
                    if (n < 0) break
                    val permitted = permit(n)
                    to.write(buffer, 0, permitted)
                    if (permitted < n) break
                }
            } catch (_: IOException) {
                // One of the sockets was closed.
            }
            end.close()
            remote.close()
        }
    }

    override fun close() {
        super.close()
        remote.close()
    }

    private companion object {
        const val ACCEPT_MS = 5_000
        const val BUFFER = 16 * 1024
    }
}

/** OkHttp uses the first function only. */
internal class MeteredSocketFactory(private val meter: Meter) : SocketFactory() {
    override fun createSocket(): Socket = MeteredSocket(meter)

    override fun createSocket(host: String?, port: Int): Socket = refuse()

    override fun createSocket(host: String?, port: Int, own: InetAddress?, ownPort: Int): Socket =
        refuse()

    override fun createSocket(host: InetAddress?, port: Int): Socket = refuse()

    override fun createSocket(
        host: InetAddress?,
        port: Int,
        own: InetAddress?,
        ownPort: Int,
    ): Socket = refuse()

    private fun refuse(): Nothing = throw UnsupportedOperationException()
}
