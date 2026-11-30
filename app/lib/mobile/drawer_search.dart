import 'package:flutter/widgets.dart';

import '../identity.dart';
import '../places_search.dart';
import '../protocol/factory/v1/factory.pb.dart';
import '../scope.dart';
import '../search_box.dart' show FoundRow;
import '../settings_view.dart' show settingsSectionsOf;
import '../sidebar.dart' show openFound;
import 'metrics.dart';

/// What Search finds, in the drawer, for [query]: the same groups, order
/// and rows as the Mac's search box, each a finger tall, or that nothing
/// matches. A tap opens one; [PhoneSearch.openFirst] (the keyboard's Go)
/// the first.
class PhoneSearchResults extends StatelessWidget {
  const PhoneSearchResults({
    super.key,
    required this.query,
    required this.onProject,
  });

  final String query;

  /// A project was chosen: the drawer's tree back, showing it.
  final ValueChanged<Project> onProject;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final groups = PhoneSearch.find(context, query);
        final glyphs = {
          for (final section in settingsSectionsOf(
            context,
            backend.workspace.workspace,
          ))
            section.id: section.glyph,
        };
        if (groups.isEmpty) {
          return Padding(
            padding: const EdgeInsets.all(Space.l),
            child: Text(
              'Nothing matches “$query”.',
              style: type.body.copyWith(color: palette.textMuted),
            ),
          );
        }
        return ListView(
          padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.m),
          children: [
            for (final group in groups) ...[
              Padding(
                padding: const EdgeInsets.fromLTRB(
                  Space.s,
                  Space.s,
                  Space.s,
                  Space.xs,
                ),
                child: Semantics(
                  header: true,
                  child: Text(
                    group.title,
                    style: type.caption.copyWith(
                      color: palette.textFaint,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
              ),
              for (final found in group.found)
                FoundRow(
                  key: ValueKey('found/${found.key}'),
                  found: found,
                  glyph: glyphs[found.section],
                  selected: false,
                  onTap: () =>
                      PhoneSearch.open(context, found, onProject: onProject),
                ),
            ],
          ],
        );
      },
    );
  }
}

/// Search on a phone: what it finds, and opening it.
abstract final class PhoneSearch {
  /// What [query] finds here, grouped and ranked as the Mac's box has it.
  static List<FoundGroup> find(BuildContext context, String query) {
    final workspace = AppScope.of(context).workspace.workspace;
    return findPlaces(
      workspace,
      query,
      settings: [
        for (final section in settingsSectionsOf(context, workspace))
          section.searchable,
      ],
    );
  }

  /// The keyboard's Go: the first of what [query] finds opens, an agent's
  /// or a chat's message box taking the cursor, since the keyboard is up
  /// already. Nothing found, nothing happens.
  static bool openFirst(
    BuildContext context,
    String query, {
    required ValueChanged<Project> onProject,
  }) {
    final first = find(context, query).firstOrNull?.found.firstOrNull;
    if (first == null) return false;
    open(context, first, onProject: onProject, focusComposer: true);
    return true;
  }

  /// Opens [found] as the Mac's box does, the drawer closing on what it
  /// leads to; a project instead brings the drawer's tree back showing it.
  static void open(
    BuildContext context,
    Found found, {
    required ValueChanged<Project> onProject,
    bool? focusComposer,
  }) {
    if (found.item case final Project project) {
      onProject(project);
      return;
    }
    openFound(context, found, focusComposer: focusComposer);
  }
}
