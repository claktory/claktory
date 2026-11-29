import Foundation
import Testing
import UIKit
import UniformTypeIdentifiers

@testable import Runner

/// What an iPad lifts when something is dragged out (DragOut.swift): only
/// the web's addresses, the one under the finger, carried as a link and as
/// a web page to browse, so Safari opens it in Split View; and a file, of
/// its kind, fetched only when a drop asks for it, its copy gone once the
/// drop has it.
@MainActor struct DragOutTests {
  private func link(_ url: String, x: Double = 0, y: Double = 0, w: Double = 100, h: Double = 44)
    -> [String: Any]
  {
    ["x": x, "y": y, "w": w, "h": h, "url": url, "label": "Open example.com"]
  }

  private func file(_ path: String) -> [String: Any] {
    ["x": 0.0, "y": 0.0, "w": 300.0, "h": 56.0, "path": path, "label": "menu.md"]
  }

  private func noFetch(_: String, _: Progress, _: @escaping (Result<URL, Error>) -> Void) {
    Issue.record("fetched before a drop asked for it")
  }

  @Test func onlyTheWebsAddressesAreLifted() {
    #expect(DragRegion(link("https://example.com/docs")) != nil)
    #expect(DragRegion(link("http://example.com")) != nil)
    #expect(DragRegion(link("file:///Users/me/secret.txt")) == nil)
    #expect(DragRegion(link("claktory://add?code=abc")) == nil)
    #expect(DragRegion(link("https://")) == nil)
    #expect(DragRegion(["url": "https://example.com"]) == nil)
    #expect(DragRegion(["x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0]) == nil)
  }

  @Test func theOneUnderTheFingerAndNothingBeside() throws {
    let regions = [
      try #require(DragRegion(link("https://a.example", x: 0, y: 0))),
      try #require(DragRegion(link("https://b.example", x: 0, y: 100))),
    ]
    #expect(DragRegion.at(CGPoint(x: 50, y: 20), in: regions)?.content == .web(URL(string: "https://a.example")!))
    #expect(DragRegion.at(CGPoint(x: 50, y: 120), in: regions)?.content == .web(URL(string: "https://b.example")!))
    #expect(DragRegion.at(CGPoint(x: 50, y: 70), in: regions) == nil)
    #expect(DragRegion.at(CGPoint(x: 150, y: 20), in: regions) == nil)
  }

  @Test func aLinkIsTheLinkAndAWebPageToBrowse() throws {
    let link = try #require(DragRegion(link("https://example.com/docs")))
    let provider = DragOut.item(for: link, fetch: noFetch).itemProvider
    #expect(provider.canLoadObject(ofClass: NSURL.self))
    #expect(provider.canLoadObject(ofClass: NSUserActivity.self))
    #expect(provider.hasItemConformingToTypeIdentifier(UTType.url.identifier))
  }

  @Test func aFileIsOfItsKindAndFetchedOnlyForADrop() async throws {
    let region = try #require(DragRegion(file("/Users/me/bakery/menu.md")))
    let share = FileManager.default.temporaryDirectory
      .appendingPathComponent("claktory-share")
      .appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: share, withIntermediateDirectories: true)
    let copy = share.appendingPathComponent("menu.md")
    var asked: [String] = []
    let provider = DragOut.item(for: region) { path, progress, done in
      asked.append(path)
      try? Data("# Menu".utf8).write(to: copy)
      progress.totalUnitCount = 6
      progress.completedUnitCount = 6
      done(.success(copy))
    }.itemProvider
    #expect(asked.isEmpty)
    #expect(provider.suggestedName == "menu.md")
    let markdown = try #require(UTType(filenameExtension: "md"))
    #expect(provider.hasItemConformingToTypeIdentifier(markdown.identifier))
    let read: String? = await withCheckedContinuation { continuation in
      _ = provider.loadFileRepresentation(forTypeIdentifier: markdown.identifier) { url, _ in
        continuation.resume(returning: url.flatMap { try? String(contentsOf: $0, encoding: .utf8) })
      }
    }
    #expect(read == "# Menu")
    #expect(asked == ["/Users/me/bakery/menu.md"])
    // The drop has its own: the app's copy goes.
    try await Task.sleep(nanoseconds: 200_000_000)
    #expect(!FileManager.default.fileExists(atPath: share.path))
  }

  @Test func aFileThatCantComeFailsTheDrop() async throws {
    let region = try #require(DragRegion(file("/Users/me/bakery/menu.md")))
    let provider = DragOut.item(for: region) { _, _, done in
      done(.failure(NSError(domain: "Claktory", code: 1, userInfo: [NSLocalizedDescriptionKey: "Not connected to Studio."])))
    }.itemProvider
    let markdown = try #require(UTType(filenameExtension: "md"))
    let (url, failed): (URL?, Bool) = await withCheckedContinuation { continuation in
      _ = provider.loadFileRepresentation(forTypeIdentifier: markdown.identifier) { url, error in
        continuation.resume(returning: (url, error != nil))
      }
    }
    #expect(url == nil)
    #expect(failed)
  }
}
