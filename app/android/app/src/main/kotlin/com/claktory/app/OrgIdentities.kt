package com.claktory.app

import android.content.Context
import android.os.Handler
import android.os.Looper
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File

internal const val ORG_IDENTITY_KEY_ALIAS = "claktory.org-identities.v1"

internal class OrgIdentityEntries(noBackup: File, appId: String, sealer: Sealer) {
    private val entries = DmKeyStore(File(noBackup, "org-identities"), appId, sealer)

    fun get(arguments: Any?): ByteArray? = entries.get(name(arguments))

    fun put(arguments: Any?) {
        val name = name(arguments)
        val bytes = (arguments as? Map<*, *>)?.get("bytes") as? ByteArray
            ?: throw DmKeyFailure(DmKeyFailure.FAILED, "There are no bytes to keep.")
        entries.put(name, bytes)
    }

    fun delete(arguments: Any?) = entries.delete(name(arguments))

    private fun name(arguments: Any?): String =
        (arguments as? Map<*, *>)?.get("name") as? String
            ?: throw DmKeyFailure(DmKeyFailure.FAILED, "That isn't an entry's name.")
}

internal class OrgIdentitiesChannel(messenger: BinaryMessenger, context: Context) :
    MethodChannel.MethodCallHandler, AutoCloseable {
    private val entries = OrgIdentityEntries(
        context.noBackupFilesDir,
        context.packageName,
        KeystoreSealer(context.applicationContext, ORG_IDENTITY_KEY_ALIAS),
    )
    private val channel = MethodChannel(messenger, "factory/org-identities")
    private val main = Handler(Looper.getMainLooper())

    init {
        channel.setMethodCallHandler(this)
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "get" -> stored(result) { entries.get(call.arguments) }
            "put" -> stored(result) {
                entries.put(call.arguments)
                null
            }
            "delete" -> stored(result) {
                entries.delete(call.arguments)
                null
            }
            else -> result.notImplemented()
        }
    }

    private fun stored(result: MethodChannel.Result, run: () -> Any?) {
        DeviceStores.thread.execute {
            val answer = try {
                Result.success(run())
            } catch (error: Exception) {
                Result.failure(error)
            }
            main.post {
                answer.fold(
                    onSuccess = { result.success(it) },
                    onFailure = { error ->
                        if (error is DmKeyFailure) result.error(error.code, error.message, null)
                        else result.error(DmKeyFailure.FAILED, "This device couldn't open its organization store.", null)
                    },
                )
            }
        }
    }

    override fun close() = channel.setMethodCallHandler(null)
}
