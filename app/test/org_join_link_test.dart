import 'package:factory_app/org/join_link.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// An organization's join link, however it reaches the app: what opens
/// Join, and what goes back to the browser.
void main() {
  Uri? join(String link) => orgJoinLink(Uri.parse(link));

  test("an organization's link opens Join, as its own canonical link", () {
    expect(
      join('https://acme.claktory.com/join'),
      Uri.parse('https://acme.claktory.com/join'),
    );
    expect(
      join('HTTPS://Acme-Labs.Claktory.COM/join'),
      Uri.parse('https://acme-labs.claktory.com/join'),
    );
    expect(join('https://abc.claktory.com/join'), isNotNull);
    expect(join('https://${'a' * 63}.claktory.com/join'), isNotNull);
  });

  test('a reserved name, a reserved prefix, xn--, a two-letter label and a '
      'deep name each go to the browser', () {
    for (final link in [
      'https://www.claktory.com/join',
      'https://WWW.claktory.com/join',
      'https://review-account.claktory.com/join',
      'https://localhost.claktory.com/join',
      'https://door-eu.claktory.com/join',
      'https://Relay-2.claktory.com/join',
      'https://claktory-labs.claktory.com/join',
      'https://xn--mnchen-3ya.claktory.com/join',
      'https://ab.claktory.com/join',
      'https://a.claktory.com/join',
      'https://${'a' * 64}.claktory.com/join',
      'https://acme.eu.claktory.com/join',
    ]) {
      expect(join(link), isNull, reason: link);
      expect(belongsInBrowser(Uri.parse(link)), isTrue, reason: link);
    }
  });

  test('anything but exactly the join link goes to the browser', () {
    for (final link in [
      'https://acme.claktory.com/',
      'https://acme.claktory.com',
      'https://acme.claktory.com/join/',
      'https://acme.claktory.com/Join',
      'https://acme.claktory.com/join/x',
      'https://acme.claktory.com/join?code=x',
      'https://acme.claktory.com/join?',
      'https://acme.claktory.com/join#x',
      'https://acme.claktory.com:8443/join',
      'https://user@acme.claktory.com/join',
      'https://-acme.claktory.com/join',
      'https://acme-.claktory.com/join',
    ]) {
      expect(join(link), isNull, reason: link);
      expect(belongsInBrowser(Uri.parse(link)), isTrue, reason: link);
    }
  });

  test('other addresses are neither a join link nor sent back', () {
    for (final link in [
      'http://acme.claktory.com/join',
      'https://claktory.com/join',
      'https://claktory.com/pair#t=abc',
      'https://acme.claktory.com.evil.example/join',
      'https://acmeclaktory.com/join',
      'https://example.com/join',
    ]) {
      expect(join(link), isNull, reason: link);
      expect(belongsInBrowser(Uri.parse(link)), isFalse, reason: link);
    }
  });

  test('claktory.com/join with no organization in it, exactly, opens the '
      "Join form; it's neither a join link nor sent back", () {
    expect(isBareJoinLink(Uri.parse('https://claktory.com/join')), isTrue);
    expect(isBareJoinLink(Uri.parse('https://CLAKTORY.COM/join')), isTrue);
    for (final link in [
      'https://claktory.com/join/',
      'https://claktory.com/JOIN',
      'https://claktory.com/join?x',
      'https://claktory.com/join#x',
      'https://claktory.com:8443/join',
      'https://user@claktory.com/join',
      'https://www.claktory.com/join',
      'http://claktory.com/join',
      'https://acme.claktory.com/join',
    ]) {
      expect(isBareJoinLink(Uri.parse(link)), isFalse, reason: link);
    }
    final bare = Uri.parse('https://claktory.com/join');
    expect(join(bare.toString()), isNull);
    expect(belongsInBrowser(bare), isFalse);
    // More on it than that: back to the browser, as the platforms let it
    // through by its shape alone. The pairing page is never sent back.
    for (final link in [
      'https://claktory.com/join?x',
      'https://claktory.com/join#y',
      'https://user@claktory.com/join',
      'https://claktory.com:8443/join',
    ]) {
      expect(belongsInBrowser(Uri.parse(link)), isTrue, reason: link);
    }
    expect(
      belongsInBrowser(Uri.parse('https://claktory.com/pair#t=abc')),
      isFalse,
    );
  });

  test("Claktory's own schemes carry a join link in link, held to the same "
      'check', () {
    final carried = Uri.encodeQueryComponent('https://acme.claktory.com/join');
    for (final scheme in ['claktory', 'claktory-dev', 'claktory-debug']) {
      expect(
        join('$scheme://join?link=$carried'),
        Uri.parse('https://acme.claktory.com/join'),
        reason: scheme,
      );
    }
    // As Windows hands it over, a slash after join, the inner link
    // encoded or not.
    for (final link in [
      'claktory://join/?link=$carried',
      'claktory://join/?link=https://acme.claktory.com/join',
    ]) {
      expect(
        join(link),
        Uri.parse('https://acme.claktory.com/join'),
        reason: link,
      );
    }
    for (final link in [
      'claktory://join?link=${Uri.encodeQueryComponent('https://www.claktory.com/join')}',
      'claktory://join?link=${Uri.encodeQueryComponent('https://acme.claktory.com/')}',
      'claktory://join?link=${Uri.encodeQueryComponent('http://acme.claktory.com/join')}',
      'claktory://join?link=${Uri.encodeQueryComponent('claktory://join?link=$carried')}',
      'claktory://join?link=$carried&link=$carried',
      'claktory://join?link=$carried&then=open',
      'claktory://join/x?link=$carried',
      'claktory://join//?link=$carried',
      'claktory://join/?link=${Uri.encodeQueryComponent('https://www.claktory.com/join')}',
      'claktory://join?link=$carried#x',
      'claktory://join',
      'claktory://join?link=%E0%A4',
      'claktory://add?link=$carried',
      'other://join?link=$carried',
    ]) {
      expect(join(link), isNull, reason: link);
      expect(belongsInBrowser(Uri.parse(link)), isFalse, reason: link);
    }
  });

  test('the browser gets the link through factory/links', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final calls = <MethodCall>[];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(const MethodChannel('factory/links'), (
          call,
        ) async {
          calls.add(call);
          return null;
        });
    addTearDown(
      () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(const MethodChannel('factory/links'), null),
    );
    await openInBrowser(Uri.parse('https://www.claktory.com/join'));
    expect(calls.single.method, 'browse');
    expect(calls.single.arguments, 'https://www.claktory.com/join');
  });
}
