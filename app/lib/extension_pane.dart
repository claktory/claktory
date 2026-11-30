import 'package:flutter/widgets.dart';

import 'agent_menu.dart' show panelCount;
import 'extensions.dart';
import 'checklist.dart'
    show
        ChecklistHelpButton,
        addGoal,
        checklistHelpTitle,
        showChecklistHelp,
        showsTeam,
        teamLeft;
import 'pane_chrome.dart' show PaneAction, PaneScaffold;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';

/// What a panel's pane header says after its name: Checklist's "4 left"
/// ([team]'s count while it shows a lead's whole team), Tasks' "1
/// running", else the title the extension's view gives itself when it
/// says more than its name.
String extensionPaneDetails(
  Extension extension,
  Agent agent,
  ExtensionView? view, {
  TeamCounts? team,
}) {
  final count = extension.id == 'checklist' && team != null
      ? teamLeft(team)
      : panelCount(agent, extension.id);
  switch (extension.id) {
    case 'checklist':
      return count == 0 ? '' : '$count left';
    case 'tasks':
      return count == 0 ? '' : '$count running';
  }
  final title = view?.title.trim() ?? '';
  return title.isEmpty || title == extension.name ? '' : title;
}

/// [agentId]'s panel for the extension [leaf] names (its id in
/// [ViewLeaf.path]) as a pane of the agent's layout: under the pane's
/// header, which names it, with [extensionPaneDetails], what the backend
/// sends for it. Nothing while the agent doesn't have it on, as the
/// backend then takes the pane away.
class ExtensionPane extends StatelessWidget {
  const ExtensionPane({super.key, required this.leaf, required this.agentId});

  final ViewLeaf leaf;
  final String agentId;

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: Listenable.merge([
        backend.workspace,
        backend.extensionView,
        backend.presentation,
        backend.teamCounts,
      ]),
      builder: (context, _) {
        final workspace = backend.workspace.workspace;
        final agent = backend.workspace.agent(agentId);
        final extension = agent == null
            ? null
            : enabledExtensions(
                workspace,
                agent,
              ).where((extension) => extension.id == leaf.path).firstOrNull;
        if (agent == null || extension == null) {
          return const SizedBox.shrink();
        }
        return PaneScaffold(
          details: extensionPaneDetails(
            extension,
            agent,
            backend.extensionView.of(extension.id, agent.id),
            team: showsTeam(backend, agent.id)
                ? backend.teamCounts.value[agent.id]
                : null,
          ),
          controls: [
            if (extension.id == 'checklist')
              ChecklistHelpButton(agentId: agent.id),
          ],
          actions: [
            if (extension.id == 'checklist') ...[
              PaneAction(
                checklistHelpTitle,
                () => showChecklistHelp(context, agent.id),
              ),
              PaneAction('Add goal…', () => addGoal(context, agent.id)),
            ],
          ],
          body: ExtensionPanel(extension: extension, agent: agent, bare: true),
        );
      },
    );
  }
}
