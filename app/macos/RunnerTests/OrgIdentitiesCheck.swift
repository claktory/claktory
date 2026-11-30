// Checks OrgIdentities.swift (factory/org-identities) without the app:
//
//   cd app/macos && swiftc -parse-as-library -o /tmp/org-identities-check \
//     Runner/DmKeys.swift Runner/OrgIdentities.swift \
//     RunnerTests/OrgIdentitiesCheck.swift && /tmp/org-identities-check
//
// Which store a build gets, and the files a build signed ad hoc keeps them
// in, in a throwaway folder it removes again.
import Darwin
import Foundation

@main
enum OrgIdentitiesCheck {
  static func main() throws {
    var failures = 0
    func check(_ ok: Bool, _ what: String, line: Int = #line) {
      if !ok {
        failures += 1
        print("FAIL line \(line): \(what)")
      }
    }

    // Which store.
    check(
      OrgIdentities.place(teamSigned: true, bundle: "dev.factory.app") == .keychain,
      "a team-signed release keeps them in the keychain")
    check(
      OrgIdentities.place(teamSigned: true, bundle: "dev.factory.app.dev") == .keychain,
      "a team-signed Dev build too")
    check(
      OrgIdentities.place(teamSigned: false, bundle: "dev.factory.app.dev") == .files,
      "an ad hoc Dev build keeps them in files")
    check(
      OrgIdentities.place(teamSigned: false, bundle: "dev.factory.app.debug") == .files,
      "an ad hoc debug build too")
    if case .unavailable = OrgIdentities.place(teamSigned: false, bundle: "dev.factory.app") {
    } else {
      check(false, "the release's bundle id signed ad hoc never falls back to a file")
    }

    // The files.
    let folder = FileManager.default.temporaryDirectory
      .appendingPathComponent("org-identities-check-\(UUID().uuidString)", isDirectory: true)
    defer { try? FileManager.default.removeItem(at: folder) }
    try OrgIdentityFiles.made(folder)
    let files = OrgIdentityFiles(folder: folder)
    func mode(_ path: String) -> Int {
      ((try? FileManager.default.attributesOfItem(atPath: path)[.posixPermissions]) as? Int) ?? -1
    }
    check(mode(folder.path) == 0o700, "the folder is 0700")
    let excluded = try folder.resourceValues(forKeys: [.isExcludedFromBackupKey])
    check(excluded.isExcludedFromBackup == true, "the folder is excluded from backup")

    check(try files.get("org-a") == nil, "nothing kept yet")
    try files.put("org-a", Data("one".utf8))
    check(try files.get("org-a") == Data("one".utf8), "kept")
    check(mode(folder.appendingPathComponent("org-a").path) == 0o600, "the file is 0600")
    try files.put("org-a", Data("two".utf8))
    check(try files.get("org-a") == Data("two".utf8), "written over whole")
    let left = try FileManager.default.contentsOfDirectory(atPath: folder.path)
    check(left == ["org-a"], "no temporary file left: \(left)")
    try files.delete("org-a")
    check(try files.get("org-a") == nil, "deleted")
    try files.delete("org-a")
    var refused = false
    do { try files.put("../escape", Data()) } catch { refused = true }
    check(refused, "a name that isn't one is refused")

    if failures > 0 {
      print("\(failures) failed")
      exit(1)
    }
    print("org identities: all checks passed")
  }
}
