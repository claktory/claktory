// Where this device keeps the organizations it joined (app/lib/org/
// identities.dart): each its own device key, pass and places, as opaque
// text by name, on `factory/org-identities` (the same calls as
// `factory/dm-keys`: put, get, delete).
//
// In the keychain as DmKeys.swift keeps direct messages' keys: a service of
// its own, this device only, never synchronized, readable after the first
// unlock; on a Mac in the data-protection keychain, in the group the signed
// entitlements give. A Mac build signed ad hoc has no such group: a build
// that isn't the release keeps them in a file instead (Application
// Support/<bundle id>/org, 0700, each file 0600, excluded from backup), as
// its connections fall back to user defaults; the release's bundle id never
// does, even signed ad hoc, and can't join an organization then.
#if canImport(Flutter)
  import Flutter
#elseif canImport(FlutterMacOS)
  import FlutterMacOS
#endif
import Foundation

/// Organization identities in files, for a Mac build signed ad hoc.
final class OrgIdentityFiles {
  let folder: URL

  init(folder: URL) { self.folder = folder }

  /// This build's own folder, made if missing.
  static func forThisApp() throws -> OrgIdentityFiles {
    let files = FileManager.default
    guard let support = files.urls(for: .applicationSupportDirectory, in: .userDomainMask).first,
      let bundle = Bundle.main.bundleIdentifier, !bundle.isEmpty
    else { throw DmKeyFailure.failed("No Application Support folder for this app.") }
    let folder = support.appendingPathComponent(bundle, isDirectory: true)
      .appendingPathComponent("org", isDirectory: true)
    try made(folder)
    return OrgIdentityFiles(folder: folder)
  }

  /// [folder], 0700 and excluded from backup.
  static func made(_ folder: URL) throws {
    do {
      try FileManager.default.createDirectory(
        at: folder, withIntermediateDirectories: true,
        attributes: [.posixPermissions: 0o700])
      try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
      var at = folder
      var values = URLResourceValues()
      values.isExcludedFromBackup = true
      try at.setResourceValues(values)
    } catch {
      throw DmKeyFailure.failed("The folder couldn't be made: \(error.localizedDescription)")
    }
  }

  private func file(_ name: String) throws -> URL {
    guard DmKeyStore.validName(name) else { throw DmKeyFailure.failed("Not an entry's name.") }
    return folder.appendingPathComponent(name)
  }

  /// Written whole, 0600, in place of what was there.
  func put(_ name: String, _ bytes: Data) throws {
    guard bytes.count <= DmKeyStore.valueLimit else {
      throw DmKeyFailure.failed("More than \(DmKeyStore.valueLimit) bytes.")
    }
    let target = try file(name)
    let temporary = folder.appendingPathComponent(".\(name).\(UUID().uuidString)")
    guard
      FileManager.default.createFile(
        atPath: temporary.path, contents: bytes, attributes: [.posixPermissions: 0o600])
    else { throw DmKeyFailure.failed("The file couldn't be written.") }
    if rename(temporary.path, target.path) != 0 {
      try? FileManager.default.removeItem(at: temporary)
      throw DmKeyFailure.failed("The file couldn't be put in place (\(errno)).")
    }
  }

  func get(_ name: String) throws -> Data? {
    let target = try file(name)
    guard FileManager.default.fileExists(atPath: target.path) else { return nil }
    guard let data = FileManager.default.contents(atPath: target.path) else {
      throw DmKeyFailure.unreadable("The file couldn't be read.")
    }
    return data
  }

  func delete(_ name: String) throws {
    let target = try file(name)
    do {
      try FileManager.default.removeItem(at: target)
    } catch CocoaError.fileNoSuchFile {
    } catch {
      throw DmKeyFailure.failed("The file couldn't be deleted: \(error.localizedDescription)")
    }
  }
}

enum OrgIdentities {
  static let channelName = "factory/org-identities"
  static let service = "com.claktory.org-identities"
  static let releaseBundle = "dev.factory.app"

  /// Where a build keeps them.
  enum Place: Equatable {
    case keychain
    case files
    /// Nowhere, saying why.
    case unavailable(String)
  }

  /// Signed by a team, the keychain; ad hoc, files, unless it's the
  /// release's bundle id.
  static func place(teamSigned: Bool, bundle: String) -> Place {
    if teamSigned { return .keychain }
    if bundle == releaseBundle {
      return .unavailable(
        "This copy of Claktory isn't signed, so it can't keep an organization's sign-in.")
    }
    return .files
  }

  private static let queue = DispatchQueue(label: "com.claktory.org-identities")

  #if canImport(Flutter) || canImport(FlutterMacOS)
    static func register(with messenger: FlutterBinaryMessenger) {
      #if os(iOS)
        let place = Place.keychain
        let keychain = DmKeyStore(group: nil, dataProtection: false, service: service)
      #else
        let place = Self.place(
          teamSigned: ConnectionStore.signedByATeam(),
          bundle: Bundle.main.bundleIdentifier ?? "")
        let keychain = DmKeyStore(
          group: DmKeyStore.entitledGroup(), dataProtection: true, service: service)
        if place == .files {
          NSLog(
            "Claktory organizations: this build is signed ad hoc, so organization identities are kept in a file")
        }
      #endif
      let channel = FlutterMethodChannel(name: channelName, binaryMessenger: messenger)
      channel.setMethodCallHandler { call, result in
        let args = call.arguments as? [String: Any] ?? [:]
        let name = args["name"] as? String ?? ""
        let bytes = (args["bytes"] as? FlutterStandardTypedData)?.data
        queue.async {
          let answer: Any?
          do {
            let files: OrgIdentityFiles?
            switch place {
            case .keychain: files = nil
            case .files: files = try OrgIdentityFiles.forThisApp()
            case .unavailable(let why): throw DmKeyFailure.failed(why)
            }
            switch call.method {
            case "put":
              guard let bytes else { throw DmKeyFailure.failed("No bytes.") }
              if let files { try files.put(name, bytes) } else { try keychain.put(name, bytes) }
              answer = nil
            case "get":
              let data = try files?.get(name) ?? (files == nil ? keychain.get(name) : nil)
              answer = data.map { FlutterStandardTypedData(bytes: $0) }
            case "delete":
              if let files { try files.delete(name) } else { try keychain.delete(name) }
              answer = nil
            default:
              answer = FlutterMethodNotImplemented
            }
          } catch let failure as DmKeyFailure {
            answer = FlutterError(code: failure.code, message: failure.message, details: nil)
          } catch {
            answer = FlutterError(code: "failed", message: "\(error)", details: nil)
          }
          DispatchQueue.main.async { result(answer) }
        }
      }
    }
  #endif
}
