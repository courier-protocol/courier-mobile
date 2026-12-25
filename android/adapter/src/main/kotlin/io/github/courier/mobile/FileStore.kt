@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE

/**
 * The state file `state` in `directory`. The directory must be private to the app and excluded
 * from backups.
 */
@CourierPlatformApi
public class FileStore(private val directory: File) : Store {
    private val file = File(directory, "state")
    private val next = File(directory, "state.new")

    override fun read(): ByteArray? = try {
        // A file far above the largest cache is not ours.
        if (file.isFile && file.length() <= MAX_BYTES) file.readBytes() else null
    } catch (_: IOException) {
        null
    }

    override fun write(state: ByteArray) {
        if (state.isEmpty()) {
            next.delete()
            if (!file.delete() && file.exists()) throw IOException("cannot delete the state")
            return
        }
        directory.mkdirs()
        FileOutputStream(next).use {
            it.write(state)
            it.fd.sync()
        }
        Files.move(next.toPath(), file.toPath(), ATOMIC_MOVE)
    }

    private companion object {
        const val MAX_BYTES = 16L * 1024 * 1024
    }
}
