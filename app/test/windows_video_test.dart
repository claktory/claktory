// A video's pane on Windows, which has no player of Claktory's own yet: it
// says so, and a video on this PC's own Claktory opens in the PC's default
// player.
import 'package:factory_app/files_on.dart';
import 'package:factory_app/pane_chrome.dart' show PaneScaffold;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/viewers/registry.dart' show viewerBody;
import 'package:factory_app/viewers/video.dart' show VideoViewer;
import 'package:factory_app/windows_video.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _path = r'C:\Users\me\clips\river.mp4';

void main() {
  late List<Object?> opened;
  late bool opens;

  setUp(() {
    opened = [];
    opens = true;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(const MethodChannel('factory/device'), (
          call,
        ) async {
          if (call.method != 'openVideo') return null;
          opened.add(call.arguments);
          return opens;
        });
  });

  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(const MethodChannel('factory/device'), null);
  });

  Future<void> show(
    WidgetTester tester, {
    bool local = true,
    String computer = '',
  }) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.windows;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(Workspace(), localBackend: local);
    await harness.show(
      tester,
      home: FilesOn(
        computerId: computer,
        child: Builder(
          builder: (context) =>
              viewerBody(context, ViewLeaf(kind: 'video', path: _path)),
        ),
      ),
    );
    await tester.pump();
  }

  testWidgets("on this PC's own Claktory: it can't play it, and Open in "
      'another app hands its path to Windows', (tester) async {
    await show(tester);
    expect(find.byType(VideoViewer), findsNothing);
    expect(find.text(windowsVideoText), findsOneWidget);
    expect(find.text(_path), findsOneWidget);

    await tester.tap(find.text(openVideoLabel));
    await tester.pump();
    expect(opened, [_path]);
    expect(find.text(openVideoFailedText), findsNothing);

    // Windows wouldn't: it says so.
    opens = false;
    await tester.tap(find.text(openVideoLabel));
    await tester.pump();
    expect(find.text(openVideoFailedText), findsOneWidget);
  });

  testWidgets('on a Claktory on another computer: the words only, the file '
      "isn't on this PC", (tester) async {
    await show(tester, local: false);
    expect(find.text(windowsVideoText), findsOneWidget);
    expect(find.text(openVideoLabel), findsNothing);
  });

  testWidgets("an agent's video on another computer: the words only, nothing "
      'to open or share here', (tester) async {
    await show(tester, computer: 'mac-mini');
    expect(find.text(windowsVideoText), findsOneWidget);
    expect(find.text(openVideoLabel), findsNothing);
    expect(tester.widget<PaneScaffold>(find.byType(PaneScaffold)).share, null);
  });
}
