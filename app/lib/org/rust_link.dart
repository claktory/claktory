// The link client in the app's Rust (app/rust/src/link.rs) as [OrgLink].
import '../tunnel/api/link.dart' as rust;
import '../tunnel_client.dart' show RustTunnels;
import 'enroll.dart';
import 'identity.dart';

class RustOrgLink implements OrgLink {
  const RustOrgLink();

  @override
  String newDeviceKey() => rust.orgNewDeviceKey();

  @override
  String endpointHex(String deviceKey) =>
      rust.orgEndpointHex(deviceKey: deviceKey);

  @override
  Future<String> request({
    required LinkAnswer answer,
    required String deviceKey,
    required String method,
    required String body,
    String? ticket,
    String? pass,
  }) async {
    await RustTunnels.load();
    try {
      return await rust.linkRequest(
        deviceKey: deviceKey,
        org: answer.org,
        endpoint: answer.enroll,
        relays: answer.relays,
        addresses: const [],
        lookup: answer.lookup,
        ticket: ticket,
        pass: pass,
        method: method,
        body: body,
      );
    } on rust.LinkError catch (error) {
      throw LinkFailure(
        code: error.code.isNotEmpty
            ? error.code
            : switch (error.kind) {
                rust.LinkErrorKind.unreachable => 'unreachable',
                rust.LinkErrorKind.later => 'later',
                _ => 'error',
              },
        message: error.message,
        unreachable: error.kind == rust.LinkErrorKind.unreachable,
      );
    }
  }

  @override
  bool passHolds(String pass, String org, String deviceKey) =>
      rust.orgCheckPass(pass: pass, org: org, deviceKey: deviceKey);
}
