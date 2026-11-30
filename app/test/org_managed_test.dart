// Settings an organization holds on a Claktory (Workspace.org): each
// shows what the organization does in a caption in place of its control,
// with a way to its settings where an app shows them; someone visiting
// sees Providers without adding or removing any; a Claktory in no
// organization is as it always was.
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/devices.dart' show DevicesSettings;
import 'package:factory_app/pipes.dart' show ConnectPipeForm;
import 'package:factory_app/provider_picker.dart'
    show ProviderPicker, ProviderSettings;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/update_check.dart' show UpdateCheckRow;
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show workspace;
import 'harness.dart';

final _member = AppInfo(
  id: 'member',
  name: 'Acme',
  state: AppState.APP_STATE_RUNNING,
  views: [AppViewSpec(id: 'main', title: 'Acme')],
);

final _orgApp = AppInfo(
  id: 'org',
  name: 'Acme',
  state: AppState.APP_STATE_RUNNING,
  views: [AppViewSpec(id: 'main', title: 'Acme')],
);

OrgHere _org({
  List<String> managed = const [],
  List<String> bundles = const ['owner'],
  String pipes = '',
  String owner = '',
  String name = 'Acme',
  List<String> kinds = const [],
}) => OrgHere(
  orgName: name,
  managed: managed,
  bundles: bundles,
  pipes: pipes,
  ownerName: owner,
  providerKinds: kinds,
);

/// A Claktory with two devices and a provider signed in, in [org]'s
/// organization when given.
Workspace _workspace({OrgHere? org, List<AppInfo> apps = const []}) {
  final snapshot = workspace()
    ..version = 'v0.1.16'
    ..latestRelease = 'v0.1.17'
    ..updateCheck = UpdateCheck(
      state: UpdateCheckState.UPDATE_CHECK_STATE_READY,
      version: 'v0.1.17',
    )
    ..remote = RemoteAccess(
      devices: [
        PairedDevice(id: 'd1', name: 'iPhone'),
        PairedDevice(id: 'd2', name: 'iPad'),
      ],
    )
    ..apps.addAll(apps);
  if (org != null) {
    snapshot
      ..org = org
      ..providers.first.heldBack = "Acme doesn't allow Anthropic here.";
  }
  return snapshot;
}

Workspace _personal() => _workspace();

Future<void> _pump(WidgetTester tester, Workspace snapshot, Widget home) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  await tester.pumpWidget(const SizedBox());
  final harness = Harness(snapshot)..appVersion = 'v0.1.16';
  await harness.show(tester, size: const Size(900, 1400), home: home);
  await pumpFrames(tester);
}

Finder _button(String label) => find.byWidgetPredicate(
  (widget) => widget is Button && widget.label == label,
);

VoidCallback? _action(WidgetTester tester, String label) =>
    tester.widget<Button>(_button(label).first).onPressed;

Widget _pipeForm() => ConnectPipeForm(
  project: Project(id: 'p1', name: 'Factory'),
  close: () {},
);

Provider _openAi() => Provider(
  id: 'openai',
  name: 'OpenAI',
  methods: [LoginMethod(id: 'api_key', label: 'OpenAI API key')],
);

/// What each managed setting lets through, where it names anything.
const _kindsFor = {'providers.kinds': 'anthropic'};

void main() {
  testWidgets('a Claktory in no organization keeps every control, with no '
      'caption about one', (tester) async {
    final personal = _personal();
    expect(personal.hasOrg(), isFalse);
    await _pump(tester, personal, ProviderSettings(workspace: personal));
    expect(find.byType(ProviderPicker), findsOneWidget);
    expect(_button('Sign out'), findsOneWidget);
    expect(find.textContaining('Acme'), findsNothing);

    await _pump(tester, personal, DevicesSettings(workspace: personal));
    expect(_action(tester, 'Add a device…'), isNotNull);
    expect(_action(tester, 'Remove'), isNotNull);
    expect(find.textContaining('Acme'), findsNothing);

    await _pump(tester, personal, UpdateCheckRow(workspace: personal));
    expect(_button('Check for updates'), findsOneWidget);
    expect(_button('Update'), findsOneWidget);
    expect(find.textContaining('every 15 minutes'), findsOneWidget);

    await _pump(tester, personal, _pipeForm());
    expect(_button('Make an invite'), findsOneWidget);
    expect(find.textContaining('Acme'), findsNothing);
  });

  group('providers', () {
    for (final key in ['providers.kinds', 'providers.org_email_only']) {
      testWidgets('$key: the organization chooses, said under the cards, '
          'and adding still works', (tester) async {
        final snapshot = _workspace(
          org: _org(managed: [key], kinds: [?_kindsFor[key]]),
          apps: [_member],
        );
        await _pump(tester, snapshot, ProviderSettings(workspace: snapshot));
        expect(
          find.text(
            'Acme chooses which providers and accounts can be used here.',
          ),
          findsOneWidget,
        );
        expect(find.text("See Acme's settings"), findsOneWidget);
        expect(find.byType(ProviderPicker), findsOneWidget);
        expect(_button('Sign out'), findsOneWidget);
      });
    }

    testWidgets('providers.kinds: only the providers it names can be added', (
      tester,
    ) async {
      final snapshot = _workspace(
        org: _org(managed: ['providers.kinds'], kinds: ['openai']),
      )..providers.add(_openAi());
      await _pump(tester, snapshot, ProviderSettings(workspace: snapshot));
      final picker = tester.widget<ProviderPicker>(find.byType(ProviderPicker));
      expect(picker.providers.map((provider) => provider.id), ['openai']);
    });

    testWidgets('providers.kinds naming none: none can be added, and it says '
        'so', (tester) async {
      final snapshot = _workspace(org: _org(managed: ['providers.kinds']));
      await _pump(tester, snapshot, ProviderSettings(workspace: snapshot));
      expect(find.byType(ProviderPicker), findsNothing);
      expect(find.text('Acme allows no providers here.'), findsOneWidget);
      // What's signed in stays, with its own controls.
      expect(_button('Sign out'), findsOneWidget);
    });

    testWidgets('a list of kinds while the organization holds none of it '
        'limits nothing', (tester) async {
      final snapshot = _workspace(org: _org(kinds: ['openai']))
        ..providers.add(_openAi());
      await _pump(tester, snapshot, ProviderSettings(workspace: snapshot));
      final picker = tester.widget<ProviderPicker>(find.byType(ProviderPicker));
      expect(picker.providers, hasLength(snapshot.providers.length));
    });

    testWidgets("why a provider's sign-ins can't be used shows under it, as "
        'Claktory says it', (tester) async {
      final snapshot = _workspace(org: _org());
      await _pump(tester, snapshot, ProviderSettings(workspace: snapshot));
      expect(find.text("Acme doesn't allow Anthropic here."), findsOneWidget);
    });

    testWidgets('someone visiting sees the providers, signs one in again, '
        'and adds or removes none', (tester) async {
      final snapshot = _workspace(
        org: _org(bundles: ['visitor'], owner: 'Alice'),
      );
      snapshot.providers.first.accounts.addAll([
        Account(id: 'x1', label: 'work', methodId: 'oauth', signInAgain: true),
        Account(id: 'x2', label: 'home', methodId: 'oauth'),
      ]);
      final harness = Harness(snapshot);
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      await harness.show(
        tester,
        size: const Size(900, 1400),
        home: ProviderSettings(workspace: snapshot),
      );
      await pumpFrames(tester);
      expect(
        find.text('Only Alice can add or remove providers here.'),
        findsOneWidget,
      );
      expect(find.text('Anthropic'), findsOneWidget);
      expect(find.byType(ProviderPicker), findsNothing);
      expect(_button('Sign out'), findsNothing);
      expect(find.textContaining('Add another'), findsNothing);
      expect(find.textContaining('Add an API key'), findsNothing);
      await tester.tap(_button('Sign in again…'));
      await pumpFrames(tester);
      expect(harness.lastStartLogin.providerId, 'anthropic');
    });

    testWidgets('someone visiting, with no one person the owner, is told '
        "it's the owner's", (tester) async {
      final snapshot = _workspace(org: _org(bundles: ['visitor']));
      await _pump(tester, snapshot, ProviderSettings(workspace: snapshot));
      expect(
        find.text(
          "Only this Claktory's owner can add or remove providers here.",
        ),
        findsOneWidget,
      );
      expect(find.byType(ProviderPicker), findsNothing);
    });

    testWidgets('an owner who also visits adds as an owner', (tester) async {
      final snapshot = _workspace(org: _org(bundles: ['visitor', 'owner']));
      await _pump(tester, snapshot, ProviderSettings(workspace: snapshot));
      expect(find.byType(ProviderPicker), findsOneWidget);
      expect(find.textContaining('Only'), findsNothing);
    });
  });

  testWidgets('updates: the organization updates it, with no Check for '
      'updates', (tester) async {
    // A member Claktory never checks: nothing is offered.
    final snapshot =
        _workspace(
            org: _org(managed: ['updates']),
            apps: [_member],
          )
          ..latestRelease = ''
          ..updateCheck = UpdateCheck();
    await _pump(tester, snapshot, UpdateCheckRow(workspace: snapshot));
    expect(find.text('v0.1.16'), findsOneWidget);
    expect(_button('Check for updates'), findsNothing);
    expect(find.textContaining('every 15 minutes'), findsNothing);
    expect(find.text('Acme updates this Claktory.'), findsOneWidget);
    expect(find.text("See Acme's settings"), findsOneWidget);
  });

  testWidgets('devices: they show, Add a device… and Remove are off, and '
      'connecting to another Claktory is still there', (tester) async {
    final snapshot = _workspace(org: _org(managed: ['devices']));
    await _pump(tester, snapshot, DevicesSettings(workspace: snapshot));
    expect(find.text('iPhone'), findsOneWidget);
    expect(find.text('iPad'), findsOneWidget);
    expect(_action(tester, 'Add a device…'), isNull);
    for (final remove in tester.widgetList<Button>(_button('Remove'))) {
      expect(remove.onPressed, isNull);
    }
    expect(_button('Remove'), findsNWidgets(2));
    expect(find.text('Acme adds and removes devices here.'), findsOneWidget);
    // No app with the organization's settings here: no link to them.
    expect(find.textContaining('See '), findsNothing);
  });

  group('pipes', () {
    testWidgets('off: Connect a pipe says so, and makes or takes no '
        'invite', (tester) async {
      final snapshot = _workspace(
        org: _org(managed: ['pipes'], pipes: 'none'),
      );
      await _pump(tester, snapshot, _pipeForm());
      expect(find.text('Acme turned pipes off here.'), findsOneWidget);
      expect(_button('Make an invite'), findsNothing);
      expect(_button('I have a code'), findsNothing);
      expect(_button('Close'), findsOneWidget);
    });

    testWidgets('within the organization: said above the invite', (
      tester,
    ) async {
      final snapshot = _workspace(
        org: _org(managed: ['pipes'], pipes: 'org'),
      );
      await _pump(tester, snapshot, _pipeForm());
      expect(find.text('Pipes here connect only within Acme.'), findsOneWidget);
      expect(_button('Make an invite'), findsOneWidget);
    });

    testWidgets('another limit: the organization chooses', (tester) async {
      final snapshot = _workspace(org: _org(managed: ['pipes']));
      await _pump(tester, snapshot, _pipeForm());
      expect(
        find.text('Acme chooses who pipes here can connect with.'),
        findsOneWidget,
      );
      expect(_button('Make an invite'), findsOneWidget);
    });

    testWidgets('not managed: as in no organization', (tester) async {
      final snapshot = _workspace(org: _org(managed: ['updates']));
      await _pump(tester, snapshot, _pipeForm());
      expect(find.textContaining('pipes here'), findsNothing);
      expect(_button('Make an invite'), findsOneWidget);
    });
  });

  testWidgets("the link goes to the organization's app here: on its own "
      'Claktory the org app; an unnamed organization is "your '
      'organization"', (tester) async {
    final own = _workspace(
      org: _org(managed: ['devices'], name: ''),
      apps: [_orgApp],
    );
    await _pump(tester, own, DevicesSettings(workspace: own));
    expect(
      find.text('Your organization adds and removes devices here.'),
      findsOneWidget,
    );
    expect(find.text("See your organization's settings"), findsOneWidget);
  });
}
