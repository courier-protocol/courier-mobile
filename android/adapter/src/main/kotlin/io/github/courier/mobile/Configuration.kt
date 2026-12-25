package io.github.courier.mobile

/** An address for a server name, in place of the resolution. For a private deployment or a test. */
public data class FixedAddress(
    /** IPv4 or IPv6 address as text. */
    val address: String,
    val port: Int = 443,
)

/** Choices of the app developer. */
public data class Configuration(
    /** Certificate authorities in DER form, in addition to the ones of the platform. */
    val additionalTrustAnchors: List<ByteArray> = emptyList(),
    val fixedAddresses: Map<String, FixedAddress> = emptyMap(),
    /** Switches the address filter off for a private deployment (spec 6.1, step 2). */
    val allowPrivateAddresses: Boolean = false,
)
