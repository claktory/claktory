import 'package:flutter/widgets.dart';

import 'app_dock.dart' show openApp;
import 'decision.dart' show QuietLink;
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';

/// A setting an organization holds on this Claktory (OrgHere.managed),
/// which no one changes here.
enum OrgManaged {
  pipes('pipes'),
  providerKinds('providers.kinds'),
  providerEmails('providers.org_email_only'),
  updates('updates'),
  devices('devices');

  const OrgManaged(this.key);

  final String key;
}

/// Whether [workspace]'s organization holds [setting] here; never on a
/// Claktory in no organization.
bool orgManages(Workspace workspace, OrgManaged setting) =>
    workspace.hasOrg() && workspace.org.managed.contains(setting.key);

/// The connected person visits this Claktory: they hold its visitor
/// bundle and not its owner's.
bool orgVisitor(Workspace workspace) =>
    workspace.hasOrg() &&
    workspace.org.bundles.contains('visitor') &&
    !workspace.org.bundles.contains('owner');

/// The organization as a sentence starts with it: "Acme", or "Your
/// organization" until it names itself.
String orgSubject(Workspace workspace) =>
    workspace.org.orgName.isEmpty ? 'Your organization' : workspace.org.orgName;

/// The organization inside a sentence: "Acme", or "your organization".
String orgObject(Workspace workspace) =>
    workspace.org.orgName.isEmpty ? 'your organization' : workspace.org.orgName;

/// The organization's, inside a sentence: "Acme's", or "your
/// organization's".
String orgPossessive(Workspace workspace) => "${orgObject(workspace)}'s";

/// What's said under Providers while the organization chooses them.
String orgProvidersText(Workspace workspace) =>
    '${orgSubject(workspace)} chooses which providers and accounts can be '
    'used here.';

/// The providers that can be added here: every one, unless the
/// organization chooses them ([OrgManaged.providerKinds]); then exactly
/// those it names, and none when it names none.
List<Provider> orgAllowedProviders(Workspace workspace) {
  if (!orgManages(workspace, OrgManaged.providerKinds)) {
    return workspace.providers;
  }
  final kinds = workspace.org.providerKinds.toSet();
  return [
    for (final provider in workspace.providers)
      if (kinds.contains(provider.id)) provider,
  ];
}

/// What's said in place of the list of providers to add when the
/// organization allows none here.
String orgNoProvidersText(Workspace workspace) =>
    '${orgSubject(workspace)} allows no providers here.';

/// What's said under Providers to someone visiting.
String orgVisitorProvidersText(Workspace workspace) =>
    workspace.org.ownerName.isEmpty
    ? "Only this Claktory's owner can add or remove providers here."
    : 'Only ${workspace.org.ownerName} can add or remove providers here.';

/// What's said where a pipe would be made, by whom the organization lets
/// pipes here connect with ([orgManages] pipes).
String orgPipesText(Workspace workspace) => switch (workspace.org.pipes) {
  'none' => '${orgSubject(workspace)} turned pipes off here.',
  'org' => 'Pipes here connect only within ${orgObject(workspace)}.',
  _ => '${orgSubject(workspace)} chooses who pipes here can connect with.',
};

/// Whether the organization turned pipes off here.
bool orgPipesOff(Workspace workspace) =>
    orgManages(workspace, OrgManaged.pipes) && workspace.org.pipes == 'none';

/// The app with the organization's settings for this Claktory: the
/// member app, or on the organization's own Claktory its org app; null
/// where neither is installed.
AppInfo? orgSettingsApp(Workspace workspace) =>
    workspace.apps.where((app) => app.id == 'member').firstOrNull ??
    workspace.apps.where((app) => app.id == 'org').firstOrNull;

/// A setting the organization holds, in place of its control: [text] as a
/// muted caption, and See Acme's settings where an app shows them.
class OrgManagedNote extends StatelessWidget {
  const OrgManagedNote({
    super.key,
    required this.workspace,
    required this.text,
  });

  final Workspace workspace;
  final String text;

  @override
  Widget build(BuildContext context) {
    final app = orgSettingsApp(workspace);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(
          text,
          style: TypeScale.of(context).caption
              .copyWith(color: Palette.of(context).textMuted),
        ),
        if (app != null)
          QuietLink(
            label: 'See ${orgPossessive(workspace)} settings',
            onTap: () => openApp(context, app, 'main'),
          ),
      ],
    );
  }
}
