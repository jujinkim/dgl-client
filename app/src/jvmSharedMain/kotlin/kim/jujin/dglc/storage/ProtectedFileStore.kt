package kim.jujin.dglc.storage

import kim.jujin.dglc.core.*
import kotlinx.serialization.json.*
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/** Whole texts sealed by this device. An implementation without device protection must not exist. */
interface ProtectedTexts {
    fun contains(reference: String): Boolean
    fun readText(reference: String): String?
    fun writeText(reference: String, text: String)
    fun deleteText(reference: String)
}

abstract class ProtectedFileStore(private val directory: File) : CredentialStore, ProtectedTexts {
    protected abstract fun protect(plain: ByteArray): ByteArray
    protected abstract fun unprotect(ciphertext: ByteArray): ByteArray
    private fun path(reference: String): File {
        require(reference.matches(Regex("[a-zA-Z0-9-]{1,80}")))
        return File(directory, "$reference.sealed")
    }
    @Synchronized override fun read(reference: String): Credential? {
        val file = path(reference)
        if (!file.exists()) return null
        check(file.length() <= 256 * 1024) { "Credential size limit exceeded" }
        val bytes = unprotect(file.readBytes())
        try {
            val value = Json.parseToJsonElement(bytes.decodeToString()).jsonObject
            return Credential(value.getValue("password").jsonPrimitive.content, value.getValue("privateKey").jsonPrimitive.content, value.getValue("passphrase").jsonPrimitive.content)
        } finally { bytes.fill(0) }
    }
    @Synchronized override fun write(reference: String, credential: Credential) {
        require(credential.privateKey.length <= 131072 && credential.password.length <= 4096 && credential.passphrase.length <= 4096)
        val file = path(reference)
        val bytes = buildJsonObject {
            put("password", credential.password); put("privateKey", credential.privateKey); put("passphrase", credential.passphrase)
        }.toString().encodeToByteArray()
        replace(file, bytes)
    }
    /** Seals [bytes] and clears them. Only the sealed form ever reaches the disk. */
    private fun replace(file: File, bytes: ByteArray) {
        val sealed = try { protect(bytes) } finally { bytes.fill(0) }
        directory.mkdirs()
        val temporary = File(directory, file.name + ".tmp")
        temporary.writeBytes(sealed)
        try { Files.move(temporary.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE) }
        catch (_: java.nio.file.AtomicMoveNotSupportedException) { Files.move(temporary.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING) }
    }
    @Synchronized override fun delete(reference: String) {
        val file = path(reference)
        check(!file.exists() || file.delete()) { "Credential deletion failed" }
    }
    // Credential references cannot contain a dot. Even identical IDs use separate files.
    private fun textPath(reference: String) = File(directory, "text." + path(reference).name)
    @Synchronized override fun contains(reference: String) = textPath(reference).exists()
    @Synchronized override fun readText(reference: String): String? {
        val file = textPath(reference)
        if (!file.exists()) return null
        check(file.length() <= MAX_TEXT_BYTES + 64) { "Protected text size limit exceeded" }
        val bytes = unprotect(file.readBytes())
        return try { bytes.decodeToString() } finally { bytes.fill(0) }
    }
    @Synchronized override fun writeText(reference: String, text: String) {
        val file = textPath(reference)
        val bytes = text.encodeToByteArray()
        if (bytes.size > MAX_TEXT_BYTES) { bytes.fill(0); error("Protected text size limit exceeded") }
        replace(file, bytes)
    }
    @Synchronized override fun deleteText(reference: String) {
        // An interrupted write can leave a sealed temporary file behind.
        val file = textPath(reference)
        Files.deleteIfExists(File(directory, file.name + ".tmp").toPath())
        Files.deleteIfExists(file.toPath())
    }
    private companion object { const val MAX_TEXT_BYTES = 4 * 1024 * 1024 }
}
