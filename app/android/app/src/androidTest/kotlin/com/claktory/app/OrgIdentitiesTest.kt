package com.claktory.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.StandardMethodCodec
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.security.KeyStore
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(AndroidJUnit4::class)
class OrgIdentitiesTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext
    private val fixture = "synthetic organization device key and pass".toByteArray()

    private fun keystore() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun call(channel: OrgIdentitiesChannel, method: String, args: Any?): Any? {
        val codec = StandardMethodCodec.INSTANCE
        val encoded = codec.encodeMethodCall(MethodCall(method, args)).apply { flip() }
        val done = CountDownLatch(1)
        var answer: Any? = null
        val result = object : MethodChannel.Result {
            override fun success(result: Any?) {
                answer = result
                done.countDown()
            }

            override fun error(code: String, message: String?, details: Any?) {
                answer = code
                done.countDown()
            }

            override fun notImplemented() {
                answer = "notImplemented"
                done.countDown()
            }
        }
        instrumentation.runOnMainSync { channel.onMethodCall(codec.decodeMethodCall(encoded), result) }
        assertTrue("$method answered", done.await(10, TimeUnit.SECONDS))
        return answer
    }

    @Test
    fun theAppsChannelSealsIdentityUnderNoBackupAndKeepsItAcrossActivities() {
        val name = "org-" + UUID.randomUUID().toString().replace("-", "").take(28)
        val args = mapOf("name" to name)
        val file = File(context.noBackupFilesDir, "org-identities/$name.key")
        val dmFolder = File(context.noBackupFilesDir, "org-identities-test-$name")
        val dm = DmKeyStore(dmFolder, context.packageName, KeystoreSealer(context, DeviceStores.DM_KEY_ALIAS))
        fun adapter(screen: Screen): OrgIdentitiesChannel {
            var channel: OrgIdentitiesChannel? = null
            screen.onActivity { channel = it.adapter(OrgIdentitiesChannel::class.java) }
            return requireNotNull(channel)
        }
        try {
            Screen.launch().use { screen ->
                val channel = adapter(screen)
                assertNull(call(channel, "get", args))
                assertNull(call(channel, "put", args + ("bytes" to fixture)))
                assertTrue(file.isFile)
                assertFalse(file.readBytes().decodeToString().contains(fixture.decodeToString()))
                val key = keystore().getKey(ORG_IDENTITY_KEY_ALIAS, null)
                assertTrue(key is javax.crypto.SecretKey)
                assertNull(key.encoded)
                dm.put(name, fixture)
                file.copyTo(File(dmFolder, "$name.key"), overwrite = true)
                val error = runCatching { dm.get(name) }.exceptionOrNull()
                assertEquals("unreadable", (error as? DmKeyFailure)?.code)
                assertEquals("notImplemented", call(channel, "list", null))
            }
            Screen.launch().use { screen ->
                val channel = adapter(screen)
                assertArrayEquals(fixture, call(channel, "get", args) as ByteArray)
                file.writeBytes(file.readBytes().also { it[it.lastIndex] = (it.last().toInt() xor 1).toByte() })
                assertEquals("unreadable", call(channel, "get", args))
                assertNull(call(channel, "delete", args))
                assertNull(call(channel, "get", args))
                assertFalse(file.exists())
            }
        } finally {
            file.delete()
            File(file.path + CredentialStore.NEW_SUFFIX).delete()
            dmFolder.deleteRecursively()
        }
    }

    @Test
    fun losingTheKeystoreKeyCannotLookLikeNeverJoining() {
        val alias = "claktory.org-identities.test.${UUID.randomUUID()}"
        val folder = File(context.noBackupFilesDir, alias)
        val index = mapOf("name" to "index")
        fun entries() = OrgIdentityEntries(folder, context.packageName, KeystoreSealer(context, alias))
        try {
            entries().put(index + ("bytes" to fixture))
            assertArrayEquals(fixture, entries().get(index))
            keystore().deleteEntry(alias)
            val error = runCatching { entries().get(index) }.exceptionOrNull()
            assertEquals("unreadable", (error as? DmKeyFailure)?.code)
        } finally {
            folder.deleteRecursively()
            keystore().deleteEntry(alias)
        }
    }
}
