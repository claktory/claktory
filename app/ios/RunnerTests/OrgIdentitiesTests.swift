import Foundation
import Security
import Testing

@testable import Runner

/// An organization's identity on an iPhone (OrgIdentities.swift): in the
/// app's own keychain, readable after the first unlock, on this device
/// only and never synchronized, so iCloud Keychain or a backup never puts
/// the same device key and pass on a second device.
@Suite(.serialized) struct OrgIdentitiesTests {
  private let store = DmKeyStore(group: nil, dataProtection: false, service: OrgIdentities.service)
  private let name = "org-test-identity"

  private func attributes() -> [String: Any]? {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: OrgIdentities.service,
      kSecAttrAccount as String: name,
      kSecAttrSynchronizable as String: kSecAttrSynchronizableAny,
      kSecReturnAttributes as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var found: CFTypeRef?
    guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess else { return nil }
    return found as? [String: Any]
  }

  @Test func keptOnThisDeviceOnlyAndNeverSynchronized() throws {
    defer { try? store.delete(name) }
    try store.put(name, Data("identity".utf8))
    #expect(try store.get(name) == Data("identity".utf8))
    let kept = try #require(attributes())
    #expect(
      kept[kSecAttrAccessible as String] as? String
        == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
    #expect((kept[kSecAttrSynchronizable as String] as? NSNumber)?.boolValue != true)
  }

  @Test func signingOutLeavesNothing() throws {
    try store.put(name, Data("identity".utf8))
    try store.delete(name)
    #expect(try store.get(name) == nil)
    #expect(attributes() == nil)
  }
}
