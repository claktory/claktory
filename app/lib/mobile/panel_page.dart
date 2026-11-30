import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import '../backend.dart';
import '../extension_pane.dart' show extensionPaneDetails;
import '../extensions.dart';
import '../identity.dart';
import '../scope.dart';
import 'header.dart';
import 'metrics.dart';
import 'navigation.dart';

/// [agentId]'s panel for [extensionId] ('checklist', 'tasks',
/// 'memory:factory') as a page to push over what shows, Back coming back.
/// The agent's layout stays as it is: the page is this device's alone.
/// Another panel of the same agent takes its place, as there's one at a
/// time.
PhoneRoute<void> panelRoute(String agentId, String extensionId) => PhoneRoute(
  id: 'panel:$agentId:${Uri.encodeComponent(extensionId)}',
  builder: (context) =>
      PhonePanelPage(agentId: agentId, extensionId: extensionId),
);

/// An agent's extension panel as a phone's page: Back, its name and what
/// it counts, over what the backend sends for it. While it shows, the
/// backend sends this device its view (ViewPanel), never adding it to the
/// agent's layout.
class PhonePanelPage extends StatefulWidget {
  const PhonePanelPage({
    super.key,
    required this.agentId,
    required this.extensionId,
  });

  final String agentId;
  final String extensionId;

  @override
  State<PhonePanelPage> createState() => _PhonePanelPageState();
}

class _PhonePanelPageState extends State<PhonePanelPage> {
  /// Every panel page showing, newest last: the backend keeps one view a
  /// connection, the newest's.
  static final _live = <_PhonePanelPageState>[];

  late final Backend _backend;
  var _closing = false;

  @override
  void initState() {
    super.initState();
    _backend = AppScope.of(context);
    _live.add(this);
    _backend.connected.addListener(_connectedChanged);
    _view();
  }

  @override
  void dispose() {
    _backend.connected.removeListener(_connectedChanged);
    _live.remove(this);
    final shown = _live.lastOrNull;
    if (shown == null) {
      fireAndLog(_backend.viewPanel(widget.agentId, ''));
    } else {
      shown._view();
    }
    super.dispose();
  }

  void _view() =>
      fireAndLog(_backend.viewPanel(widget.agentId, widget.extensionId));

  /// A new connection knows nothing of the last one's view.
  void _connectedChanged() {
    if (_backend.connected.value && _live.lastOrNull == this) _view();
  }

  /// The agent or its extension went (turned off, say): the page goes
  /// with it, as its pane does on a Mac, when it's the one showing.
  void _gone() {
    if (_closing) return;
    _closing = true;
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      if (ModalRoute.of(context)?.isCurrent ?? false) {
        PhoneRoutes.of(context)?.pop<void>();
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: Listenable.merge([backend.workspace, backend.extensionView]),
      builder: (context, _) {
        final agent = backend.workspace.agent(widget.agentId);
        final extension = agent == null
            ? null
            : enabledExtensions(backend.workspace.workspace, agent)
                  .where((extension) => extension.id == widget.extensionId)
                  .firstOrNull;
        if (agent == null || extension == null) {
          _gone();
          return _frame(context, title: '', line: '', body: null);
        }
        _closing = false;
        final details = extensionPaneDetails(
          extension,
          agent,
          backend.extensionView.of(extension.id, agent.id),
        );
        return _frame(
          context,
          title: extension.name,
          line: [agent.name, if (details.isNotEmpty) details].join(' · '),
          body: ExtensionPanel(
            key: ValueKey('${extension.id}/${agent.id}'),
            extension: extension,
            agent: agent,
            bare: true,
          ),
        );
      },
    );
  }

  Widget _frame(
    BuildContext context, {
    required String title,
    required String line,
    required Widget? body,
  }) {
    final palette = Palette.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneHeader(
          leading: HeaderButton.back(
            onTap: () => PhoneRoutes.of(context)?.pop<void>(),
          ),
          title: Text(
            title,
            style: PhoneType.emphasis.copyWith(color: palette.text),
          ),
          marks: line.isEmpty
              ? null
              : Text(
                  line,
                  style: PhoneType.caption.copyWith(color: palette.textMuted),
                ),
        ),
        Expanded(child: body ?? const SizedBox.shrink()),
      ],
    );
  }
}
