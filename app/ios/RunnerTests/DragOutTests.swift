import Foundation
import Testing
import UIKit
import UniformTypeIdentifiers

@testable import Runner

/// What an iPad lifts when a link is dragged out (DragOut.swift): only the
/// web's addresses, the one under the finger, carried as a link and as a
/// web page to browse, so Safari opens it in Split View.
@MainActor struct DragOutTests {
  private func link(_ url: String, x: Double = 0, y: Double = 0, w: Double = 100, h: Double = 44)
    -> [String: Any]
  {
    ["x": x, "y": y, "w": w, "h": h, "url": url, "label": "Open example.com"]
  }

  @Test func onlyTheWebsAddressesAreLifted() {
    #expect(DragLink(link("https://example.com/docs")) != nil)
    #expect(DragLink(link("http://example.com")) != nil)
    #expect(DragLink(link("file:///Users/me/secret.txt")) == nil)
    #expect(DragLink(link("claktory://add?code=abc")) == nil)
    #expect(DragLink(link("https://")) == nil)
    #expect(DragLink(["url": "https://example.com"]) == nil)
  }

  @Test func theLinkUnderTheFingerAndNothingBeside() throws {
    let links = [
      try #require(DragLink(link("https://a.example", x: 0, y: 0))),
      try #require(DragLink(link("https://b.example", x: 0, y: 100))),
    ]
    #expect(DragLink.at(CGPoint(x: 50, y: 20), in: links)?.url.host == "a.example")
    #expect(DragLink.at(CGPoint(x: 50, y: 120), in: links)?.url.host == "b.example")
    #expect(DragLink.at(CGPoint(x: 50, y: 70), in: links) == nil)
    #expect(DragLink.at(CGPoint(x: 150, y: 20), in: links) == nil)
  }

  @Test func theItemIsTheLinkAndAWebPageToBrowse() throws {
    let link = try #require(DragLink(link("https://example.com/docs")))
    let provider = DragOut.item(for: link).itemProvider
    #expect(provider.canLoadObject(ofClass: NSURL.self))
    #expect(provider.canLoadObject(ofClass: NSUserActivity.self))
    #expect(provider.hasItemConformingToTypeIdentifier(UTType.url.identifier))
  }
}
