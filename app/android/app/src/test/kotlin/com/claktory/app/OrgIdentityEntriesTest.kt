package com.claktory.app

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class OrgIdentityEntriesTest {
    @get:Rule val folder = TemporaryFolder()

    private val appId = "com.claktory.app.dev"
    private val orgName = "org-0123456789abcdef0123456789ab"
    private val index = "[\"$orgName\"]".toByteArray()
    private val first = "synthetic first organization key and pass".toByteArray()
    private val renewed = "synthetic renewed organization key and pass".toByteArray()
    private val orgKey = SoftwareSealer()

    private fun entries() = OrgIdentityEntries(folder.root, appId, orgKey)
    private fun named(name: String) = mapOf("name" to name)
    private fun value(name: String, bytes: ByteArray) = named(name) + ("bytes" to bytes)

    @Test
    fun replacingAndForgettingAnIdentityDoesNotTouchItsIndexOrPersonalStores() {
        val dmKeys = DmKeyStore(File(folder.root, DmKeyStore.FOLDER), appId, SoftwareSealer())
        dmKeys.put(orgName, first)
        val personal = CredentialStore(File(folder.root, CredentialStore.FILE_NAME), appId, SoftwareSealer())
        personal.read()
        personal.write(mapOf("current" to "synthetic-personal-place"))
        assertNull(entries().get(named(orgName)))
        entries().put(value("index", index))
        entries().put(value(orgName, first))
        entries().put(value(orgName, renewed))
        personal.reset()

        assertArrayEquals(renewed, entries().get(named(orgName)))
        assertArrayEquals(index, entries().get(named("index")))
        assertArrayEquals(first, dmKeys.get(orgName))
        entries().delete(named(orgName))
        entries().delete(named(orgName))
        assertNull(entries().get(named(orgName)))
        assertArrayEquals(index, entries().get(named("index")))
        assertArrayEquals(first, dmKeys.get(orgName))
    }

    @Test
    fun invalidChannelArgumentsCannotReplaceOrForgetAKeptIdentity() {
        entries().put(value(orgName, first))
        for (bad in listOf(null, "not-a-map", named("../$orgName"), mapOf("name" to 7))) {
            assertEquals("failed", assertThrows(DmKeyFailure::class.java) { entries().get(bad) }.code)
            assertEquals("failed", assertThrows(DmKeyFailure::class.java) { entries().delete(bad) }.code)
        }
        val wrongType = named(orgName) + ("bytes" to "synthetic value not to disclose")
        val error = assertThrows(DmKeyFailure::class.java) { entries().put(wrongType) }
        assertEquals("failed", error.code)
        assertFalse(error.toString().contains(wrongType.getValue("bytes")))
        val oversized = value(orgName, ByteArray(4097))
        assertEquals("failed", assertThrows(DmKeyFailure::class.java) { entries().put(oversized) }.code)
        assertArrayEquals(first, entries().get(named(orgName)))
    }
}
