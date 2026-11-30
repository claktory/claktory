package com.claktory.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PairLinksTest {
    @Test
    fun thePagesLinkWithItsCodeInTheFragment() {
        assertTrue(PairLinks.isPairLink("https://claktory.com/pair#t=abc&name=Studio&e=def&a=10.0.0.2%3A7420"))
        assertTrue(PairLinks.isPairLink("https://claktory.com/pair"))
        assertTrue("scheme and host aren't case-sensitive", PairLinks.isPairLink("HTTPS://Claktory.COM/pair#t=abc"))
    }

    @Test
    fun nothingElseOnTheWeb() {
        for (link in listOf(
            "http://claktory.com/pair#t=abc",
            "https://www.claktory.com/pair#t=abc",
            "https://claktory.com.evil.example/pair#t=abc",
            "https://evil.example/pair#t=abc",
            "https://claktory.com:8443/pair#t=abc",
            "https://user@claktory.com/pair#t=abc",
            "https://claktory.com/pair/#t=abc",
            "https://claktory.com/Pair#t=abc",
            "https://claktory.com/pairing#t=abc",
            "https://claktory.com/pair/x#t=abc",
            "https://claktory.com/%70air#t=abc",
            "https://claktory.com/android",
            "claktory://add?code=abc",
            "not a link",
            "",
        )) {
            assertFalse(link, PairLinks.isPairLink(link))
        }
    }
}

class JoinLinksTest {
    @Test
    fun anOrganizationsJoinLinkReachesTheApp() {
        assertTrue(JoinLinks.isJoinLink("https://acme.claktory.com/join"))
        assertTrue("scheme and host aren't case-sensitive", JoinLinks.isJoinLink("HTTPS://Acme.Claktory.COM/join"))
        // Which labels are an organization's, and the query, are the app's
        // one check, which sends the rest back to the browser.
        assertTrue(JoinLinks.isJoinLink("https://www.claktory.com/join"))
        assertTrue(JoinLinks.isJoinLink("https://acme.claktory.com/join?x=1"))
        assertTrue("claktory.com's own: Join an organization's form", JoinLinks.isJoinLink("https://claktory.com/join"))
        assertTrue(JoinLinks.isJoinLink("HTTPS://Claktory.com/join#x"))
    }

    @Test
    fun nothingElseReachesTheAppsDart() {
        for (link in listOf(
            "http://acme.claktory.com/join",
            "http://claktory.com/join",
            "https://claktory.com:443/join",
            "https://ana@claktory.com/join",
            "https://claktory.com/join/",
            "https://claktory.com/pair",
            "https://.claktory.com/join",
            "https://a.b.claktory.com/join",
            "https://acme.claktory.com.evil.example/join",
            "https://acmeclaktory.com/join",
            "https://acme.claktory.com:8443/join",
            "https://user@acme.claktory.com/join",
            "https://acme.claktory.com/",
            "https://acme.claktory.com/join/",
            "https://acme.claktory.com/Join",
            "https://acme.claktory.com/%6Aoin",
            "https://acme_x.claktory.com/join",
            "https://acme.claktory.com",
            "claktory://join?link=https://acme.claktory.com/join",
            "not a link",
            "",
        )) {
            assertFalse(link, JoinLinks.isJoinLink(link))
        }
    }
}

class BrowseTest {
    @Test
    fun theBrowserGetsAnHttpsAddress() {
        assertTrue(LinksChannel.browsable("https://www.claktory.com/join"))
        assertTrue(LinksChannel.browsable("HTTPS://acme.claktory.com/join?x=1#y"))
        assertTrue(LinksChannel.browsable("https://example.com/" + "a".repeat(LinksChannel.MAX_LINK - 20)))
    }

    @Test
    fun nothingElseStartsAnything() {
        for (link in listOf(
            "file:///data/data/com.claktory.app/no_backup/org-identities",
            "intent://scan/#Intent;scheme=zxing;package=com.example;end",
            "intent:#Intent;action=android.intent.action.DIAL;end",
            "content://com.claktory.app.files/x",
            "http://www.claktory.com/join",
            "javascript:alert(1)",
            "claktory://join?link=x",
            "https:///join",
            "https:join",
            "https://example.com/" + "a".repeat(LinksChannel.MAX_LINK),
            "not a link",
            "",
        )) {
            assertFalse(link, LinksChannel.browsable(link))
        }
    }
}
