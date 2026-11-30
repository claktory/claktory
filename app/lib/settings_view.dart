import 'dart:async';

import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'account.dart';
import 'app_source.dart' show AppSourceButton;
import 'avatar.dart';
import 'backend.dart';
import 'errands/browser_session.dart' show agentBrowserAvailable;
import 'errands/mac_browser.dart' show macBrowserAnchor;
import 'errands/signup_email.dart' show signupEmailAnchor;
import 'errands/browser_settings.dart' show AgentBrowserSettings;
import 'browser/browser_log.dart'
    show BrowserLogSettings, browserControlAvailable;
import 'claktory_identity.dart'
    show
        ClaktoryIdentity,
        claktoryColor,
        claktoryNameInSettings,
        claktoryNameInText;
import 'controls.dart';
import 'device_kind.dart' show thisDeviceKindForHello;
import 'device_activity.dart'
    show DeviceActivitySettings, deviceActivityAvailable;
import 'computers.dart' show ComputersSettings;
import 'devices.dart';
import 'diagnostics.dart' show DiagnosticsSettings;
import 'find.dart' show FindScope;
import 'ipad/settings_keys.dart'
    show FocusSettingsSearchIntent, WorkbenchSettings;
import 'forms.dart' show AgentListField;
import 'identity.dart';
import 'keep_awake_card.dart'
    show keepAwakeHolding, keepAwakeLabel, keepAwakeNote, keepAwakeOnBattery;
import 'lid_closed.dart';
import 'mobile/header.dart';
import 'mobile/input.dart' show InputKind;
import 'mobile/platform_policy.dart' show PhonePlatformPolicy;
import 'mobile/metrics.dart';
import 'model_select.dart' show ModelSelect;
import 'mobile/navigation.dart';
import 'mobile/presentation.dart' show SheetAction, showActions;
import 'move.dart' show BackendMove, MoveSettingRow;
import 'focus_layout_settings.dart';
import 'notification_settings.dart'
    show NotificationSettingsView, notificationsSummary;
import 'open_filling_window.dart' show OpenFillingWindowSettings;
import 'pane_chrome.dart';
import 'pipes.dart' show PortalGlyph;
import 'protocol/factory/v1/factory.pb.dart';
import 'provider_picker.dart' show ProviderSettings;
import 'remove_mac.dart';
import 'report_types.dart' show ReportTypesSettings, reportTypesAvailable;
import 'org_places.dart' show OrgAccountRows;
import 'scope.dart';
import 'security_settings.dart'
    show SecuritySettings, containmentOffered, securitySection;
import 'secrets.dart';
import 'shortcuts.dart' show knowsShortcuts;
import 'shortcuts_settings.dart';
import 'setup.dart' show SetupScope, SetupStage, thisComputer;
import 'transcript.dart';
import 'tell_rivet.dart';
import 'update_check.dart' show UpdateCheckRow;
import 'viewers/file_cache.dart' show keepsFiles;
import 'viewers/file_cache_setting.dart' show FileCacheSetting;
import 'rail.dart' show ClaktoriesScope;
import 'selection.dart';
import 'settings_search.dart';
import 'permissions_settings.dart' show DevicePermissions;
import 'login.dart' show providerAccountAnchor;
import 'settings_shell.dart';
import 'voice.dart' show KeptRecordings, VoiceSettings, voiceKnown;
import 'windows_caption.dart' show CaptionGap;
import 'zoom.dart' show ZoomSetting, zoomsHere;

/// Settings: the Claktory's sections under
/// its name, then this device's own, with search always on screen. Wide
/// enough ([settingsWide]), an index on the left and one section beside
/// it; narrower (a phone, or a pane beside a conversation), the sections
/// as a list, each a page with Back. On a Mac, a pane beside the
/// conversation ([InPane]); on a phone, or with no agent to show it beside,
/// it replaces the agent view until closed with Done or Esc.
class SettingsView extends StatelessWidget {
  const SettingsView({super.key, this.section, this.setting = ''});

  /// On a phone, the section this page shows (its id, "devices"); null
  /// lists them all.
  final String? section;

  /// On a phone's section page, the setting brought into view and marked
  /// as it opens ("zoom"); empty for none.
  final String setting;

  @override
  Widget build(BuildContext context) {
    final inPane = InPane.of(context);
    // A phone lists the sections, each a page of its own.
    if (!inPane && isPhoneLayout(context)) {
      final section = this.section;
      return section == null
          ? const _PhoneSettings()
          : _PhoneSettingsPage(id: section, setting: setting);
    }
    return _SettingsFrame(inPane: inPane);
  }
}

/// Whether Settings, [width] wide, shows the index beside one section:
/// room for the index (220px × the text factor, up to 1.6×) and
/// 420px × the text factor for the section; 640px at the standard size.
bool settingsWide(BuildContext context, double width) {
  final scale = _textScale(context);
  return width >= 220 * (scale > 1.6 ? 1.6 : scale) + 420 * scale;
}

/// How many Claktories this device has saved: their pages name theirs
/// when there's more than one.
int _claktoriesSaved(BuildContext context) =>
    ClaktoriesScope.of(context)?.all.length ?? 1;

/// The section each Claktory's Settings last showed in this session, which
/// it opens on again: nothing kept once the app quits.
final _settingsShown = Expando<ValueNotifier<String?>>('settings shown');

/// The section [backend]'s Settings shows, or last showed; null before it
/// showed any.
ValueNotifier<String?> settingsShownOf(Backend backend) =>
    _settingsShown[backend] ??= ValueNotifier(null);

/// The device's own kind, as Settings names its row: "This Mac".
String get thisDeviceTitle => 'This $thisDeviceKind';

/// Settings on a Mac or an iPad, as a page or a pane: wide, the index and
/// one section; narrow, the list, then a section with Back.
class _SettingsFrame extends StatefulWidget {
  const _SettingsFrame({required this.inPane});

  final bool inPane;

  @override
  State<_SettingsFrame> createState() => _SettingsFrameState();
}

class _SettingsFrameState extends State<_SettingsFrame> {
  final _query = TextEditingController();
  final _searchFocus = FocusNode(debugLabel: 'Search Settings');
  final _indexFocus = FocusNode(debugLabel: 'Settings index');
  final _anchors = GlobalKey<SettingAnchorsState>();
  ValueNotifier<String?>? _place;

  /// The section shown, by id.
  late String _selected;

  /// Narrow: a section's page is shown over the list.
  var _paged = false;

  /// Wide or narrow at the last layout.
  var _wide = true;

  @override
  void initState() {
    super.initState();
    _query.addListener(_queried);
    _sectionSearch.addListener(_sectionSearchChanged);
  }

  /// ⌘F's field changed hands: the find scope's follows, so a ⌘F from
  /// anywhere in Settings (its own list too) goes there.
  void _sectionSearchChanged() {
    if (mounted) setState(() {});
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final backend = AppScope.of(context);
    final place = backend.settingsSection;
    if (place == _place) return;
    _place?.removeListener(_wanted);
    // Opens on the section last shown in this session, else Profile.
    _selected = settingsShownOf(backend).value ?? 'profile';
    _place = place..addListener(_wanted);
    _wanted();
  }

  @override
  void dispose() {
    _place?.removeListener(_wanted);
    _query.dispose();
    _searchFocus.dispose();
    _indexFocus.dispose();
    _sectionSearch.dispose();
    super.dispose();
  }

  void _queried() {
    final words = _query.text;
    if (words == _queriedFor) return;
    _queriedFor = words;
    setState(() => _picked = null);
  }

  /// What was typed when [_picked] was last reset: a selection's move
  /// isn't a new search.
  String _queriedFor = '';

  /// The result shown beside the results, by place among them; null
  /// before one is picked.
  int? _picked;

  /// A link or an agent asked for a place in Settings
  /// ([Backend.settingsSection]): its section, its setting marked.
  void _wanted() {
    final place = _place?.value;
    if (place == null) return;
    _place!.value = null;
    final wanted = settingsPlaceOf(place);
    final workspace = AppScope.of(context).workspace.workspace;
    // Not in Settings now (Account while signed out, say): Settings as it
    // was.
    if (!settingsSectionsOf(
      context,
      workspace,
    ).any((section) => section.id == wanted.section)) {
      return;
    }
    _open(wanted.section, wanted.setting);
  }

  /// Shows [section], and [setting] in it marked.
  void _open(String section, [String setting = '']) {
    settingsShownOf(AppScope.of(context)).value = section;
    setState(() {
      _selected = section;
      _paged = true;
    });
    SettingAnchors.revealWhenReady(_anchors, setting);
  }

  void _close() => AppScope.scope(context).page.value = AppPage.agent;

  /// Esc: clears search, then goes back to the list from a section's
  /// page, then closes Settings.
  void _escape() {
    if (_query.text.isNotEmpty) {
      _query.clear();
      return;
    }
    if (!_wide && _paged) {
      setState(() => _paged = false);
      return;
    }
    _close();
  }

  /// ↑/↓ in the index: the section before or after the one shown; while
  /// something's typed, the result before or after the one picked.
  void _step(List<SettingsSection> sections, int by) {
    if (_query.text.trim().isNotEmpty) {
      final results = [
        for (final result in _found(sections))
          if (!result.isAnswer) result,
      ];
      if (results.isEmpty) return;
      final next = ((_picked ?? (by > 0 ? -1 : results.length)) + by).clamp(
        0,
        results.length - 1,
      );
      _pick(results, next);
      return;
    }
    final at = sections.indexWhere((section) => section.id == _selected);
    final next = (at < 0 ? 0 : at + by).clamp(0, sections.length - 1);
    _open(sections[next].id);
  }

  void _focusSearch() {
    // A section with a search of its own while it shows: there.
    final (field, words) = _sectionSearch.own ?? (_searchFocus, _query);
    field.requestFocus();
    words.selection = TextSelection(
      baseOffset: 0,
      extentOffset: words.text.length,
    );
  }

  final _sectionSearch = SectionSearch();

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final scope = AppScope.scope(context);
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): _escape,
        const SingleActivator(LogicalKeyboardKey.keyF, meta: true):
            _focusSearch,
        const SingleActivator(LogicalKeyboardKey.keyF, control: true):
            _focusSearch,
      },
      child: FocusScope(
        autofocus: !widget.inPane,
        // On an iPad, the system's menu's Search Settings (hold ⌘; ⌘F)
        // while Settings is shown (ipad/settings_keys.dart).
        child: Actions(
          actions: {
            FocusSettingsSearchIntent:
                CallbackAction<FocusSettingsSearchIntent>(
                  onInvoke: (_) {
                    _focusSearch();
                    return null;
                  },
                ),
          },
          child: _SectionSearchScope(
            search: _sectionSearch,
            // Find (⌘F, the iPad header's magnifier) goes to the search field,
            // what's in it selected.
            child: WorkbenchSettings(
              child: FindScope.field(
                field: _sectionSearch.own?.$1 ?? _searchFocus,
                words: _sectionSearch.own?.$2 ?? _query,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (!widget.inPane)
                      WindowDrag(
                        child: Container(
                          // Taller only when its words are: the largest text.
                          constraints: const BoxConstraints(
                            minHeight: titleBarHeight,
                          ),
                          padding: const EdgeInsets.only(
                            left: Space.xl,
                            right: Space.m,
                          ),
                          decoration: BoxDecoration(
                            border: Border(
                              bottom: BorderSide(color: palette.hairline),
                            ),
                          ),
                          child: CaptionGap(
                            child: Row(
                              children: [
                                Expanded(
                                  child: Text(
                                    'Settings',
                                    style: TypeScale.of(context).label.copyWith(
                                      color: palette.text,
                                      fontWeight: FontWeight.w600,
                                    ),
                                  ),
                                ),
                                Button(label: 'Done', onPressed: _close),
                              ],
                            ),
                          ),
                        ),
                      ),
                    Expanded(
                      child: ListenableBuilder(
                        listenable: scope.backend.workspace,
                        builder: (context, _) {
                          final sections = settingsSectionsOf(
                            context,
                            scope.backend.workspace.workspace,
                          );
                          return LayoutBuilder(
                            builder: (context, constraints) {
                              _wide = settingsWide(
                                context,
                                constraints.maxWidth,
                              );
                              return _wide
                                  ? _wideLayout(context, sections)
                                  : _narrowLayout(context, sections);
                            },
                          );
                        },
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  SettingsSection _shown(List<SettingsSection> sections) =>
      sections.where((section) => section.id == _selected).firstOrNull ??
      sections.first;

  /// Shows [results]' [at]th, staying in the results.
  void _pick(List<SettingsResult> results, int at) {
    setState(() => _picked = at);
    _open(results[at].section, results[at].setting);
  }

  Widget _search(List<SettingsSection> sections, List<SettingsResult> found) {
    final results = [
      for (final result in found)
        if (!result.isAnswer) result,
    ];
    return CallbackShortcuts(
      bindings: {
        if (results.isNotEmpty) ...{
          const SingleActivator(LogicalKeyboardKey.arrowDown): () =>
              _step(sections, 1),
          const SingleActivator(LogicalKeyboardKey.arrowUp): () =>
              _step(sections, -1),
        },
      },
      child: SettingsSearchField(
        controller: _query,
        focusNode: _searchFocus,
        onSubmitted: () {
          if (results.isNotEmpty) _pick(results, _picked ?? 0);
        },
      ),
    );
  }

  List<SettingsResult> _found(List<SettingsSection> sections) => searchSettings(
    [for (final section in sections) section.searchable],
    _query.text,
    device: thisDeviceKind,
  );

  /// The index's or the list's rows: search results while something's
  /// typed; else the Claktory's heading, its sections, a gap and the
  /// device's row.
  List<Widget> _rows(
    BuildContext context,
    List<SettingsSection> sections,
    List<SettingsResult> found, {
    required bool list,
  }) {
    if (_query.text.trim().isNotEmpty) {
      return [
        if (found.isEmpty) SettingsNoResults(query: _query.text),
        for (final (i, result) in found.indexed)
          SettingsResultRow(
            result: result,
            first: i == 0,
            selected:
                !list && _picked != null && _picked == _resultIndex(found, i),
            onTap: () {
              final results = [
                for (final each in found)
                  if (!each.isAnswer) each,
              ];
              final at = results.indexOf(result);
              if (at >= 0) _pick(results, at);
            },
          ),
      ];
    }
    final palette = Palette.of(context);
    final claktory = sections.where((section) => !section.device).toList();
    return [
      const Padding(
        padding: EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, Space.xs),
        child: SettingsClaktoryHeading(),
      ),
      for (final (i, section) in claktory.indexed) ...[
        if (list && i > 0 && claktory[i - 1].group != section.group)
          Padding(
            padding: const EdgeInsets.symmetric(
              horizontal: Space.s,
              vertical: Space.xs,
            ),
            child: Container(height: 1, color: palette.hairline),
          ),
        _row(section, list: list),
      ],
      // This device's row, a hairline apart from the Claktory's.
      for (final section in sections.where((section) => section.device)) ...[
        Padding(
          padding: const EdgeInsets.fromLTRB(
            Space.s,
            Space.m,
            Space.s,
            Space.m,
          ),
          child: Container(height: 1, color: palette.hairline),
        ),
        _row(section, list: list),
      ],
    ];
  }

  /// [found]'s [i]th as a place among the results that lead somewhere.
  static int _resultIndex(List<SettingsResult> found, int i) =>
      found.take(i).where((result) => !result.isAnswer).length;

  Widget _row(SettingsSection section, {required bool list}) =>
      SettingsSectionRow(
        key: ValueKey('settings-row:${section.id}'),
        title: section.title,
        glyph: section.glyph,
        summary: section.summary,
        selected: !list && section.id == _selected,
        list: list,
        onTap: () {
          // A row tapped in the index gives the index the keys, so ↑/↓
          // step on from there (an iPad's keyboard, line 128).
          if (!list) _indexFocus.requestFocus();
          _open(section.id);
        },
      );

  Widget _wideLayout(BuildContext context, List<SettingsSection> sections) {
    final palette = Palette.of(context);
    final scale = _textScale(context);
    final found = _found(sections);
    final shown = _shown(sections);
    return Row(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Container(
          width: 220 * (scale > 1.6 ? 1.6 : scale),
          decoration: BoxDecoration(
            color: palette.sidebar,
            border: Border(right: BorderSide(color: palette.hairline)),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(
                  Space.s,
                  Space.m,
                  Space.s,
                  Space.s,
                ),
                child: _search(sections, found),
              ),
              Expanded(
                child: CallbackShortcuts(
                  bindings: {
                    const SingleActivator(LogicalKeyboardKey.arrowUp): () =>
                        _step(sections, -1),
                    const SingleActivator(LogicalKeyboardKey.arrowDown): () =>
                        _step(sections, 1),
                  },
                  child: Focus(
                    focusNode: _indexFocus,
                    skipTraversal: true,
                    child: ListView(
                      padding: const EdgeInsets.fromLTRB(
                        Space.s,
                        0,
                        Space.s,
                        Space.l,
                      ),
                      children: _rows(context, sections, found, list: false),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
        Expanded(
          child: _SectionBody(
            key: ValueKey('settings-section:${shown.id}'),
            anchors: _anchors,
            section: shown,
          ),
        ),
      ],
    );
  }

  Widget _narrowLayout(BuildContext context, List<SettingsSection> sections) {
    final palette = Palette.of(context);
    if (_paged) {
      final shown = _shown(sections);
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // Back and the section's title, where the list was.
          Container(
            padding: const EdgeInsets.symmetric(
              horizontal: Space.s,
              vertical: Space.xs,
            ),
            decoration: BoxDecoration(
              border: Border(bottom: BorderSide(color: palette.hairline)),
            ),
            child: Row(
              children: [
                GlyphButton(
                  label: 'Back',
                  active: false,
                  onTap: () => setState(() => _paged = false),
                  glyph: (color) => ExtensionGlyph(
                    icon: 'chevron-left',
                    name: '',
                    color: color,
                  ),
                ),
                const SizedBox(width: Space.xs),
                Expanded(
                  child: Text(
                    shown.title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TypeScale.of(context).emphasis
                        .copyWith(color: palette.text),
                  ),
                ),
              ],
            ),
          ),
          Expanded(
            child: _SectionBody(
              key: ValueKey('settings-page:${shown.id}'),
              anchors: _anchors,
              section: shown,
              titled: false,
              claktoryLine: !shown.device && _claktoriesSaved(context) > 1,
            ),
          ),
        ],
      );
    }
    final found = _found(sections);
    return ListView(
      padding: const EdgeInsets.fromLTRB(Space.s, Space.m, Space.s, Space.l),
      children: [
        _search(sections, found),
        const SizedBox(height: Space.s),
        ..._rows(context, sections, found, list: true),
      ],
    );
  }
}

/// One section, as the wide layout shows it beside the index or the
/// narrow one as a page: at most 640px wide from the top, its title in
/// title type ([titled]), then its rows; on a page when more than one
/// Claktory is saved, its Claktory's dot and name first ([claktoryLine]).
class _SectionBody extends StatefulWidget {
  const _SectionBody({
    super.key,
    required this.anchors,
    required this.section,
    this.titled = true,
    this.claktoryLine = false,
  });

  final GlobalKey<SettingAnchorsState> anchors;
  final SettingsSection section;
  final bool titled;
  final bool claktoryLine;

  @override
  State<_SectionBody> createState() => _SectionBodyState();
}

class _SectionBodyState extends State<_SectionBody> {
  final _scroll = ScrollController();

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final section = widget.section;
    final backend = AppScope.of(context);
    // Each in one column at most 640px wide, from the top, its title and
    // labels on one left edge.
    Widget centered(Widget child) => Align(
      alignment: Alignment.topCenter,
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 640),
        child: SizedBox(
          width: double.infinity,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: Space.xl),
            child: child,
          ),
        ),
      ),
    );
    return SelectableArea(
      child: SettingAnchors(
        key: widget.anchors,
        // Every row laid out, not only those near the window: a link or a
        // result goes to one far down.
        child: SingleChildScrollView(
          controller: _scroll,
          padding: const EdgeInsets.symmetric(vertical: Space.xl),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (widget.claktoryLine)
                centered(
                  Padding(
                    padding: const EdgeInsets.only(bottom: Space.m),
                    child: SettingsClaktoryLine(
                      name: claktoryNameInSettings(backend),
                      color: claktoryColor(backend),
                      style: TypeScale.of(context).caption
                          .copyWith(color: palette.textMuted),
                    ),
                  ),
                ),
              if (widget.titled)
                centered(
                  Padding(
                    padding: const EdgeInsets.only(bottom: Space.l),
                    child: Semantics(
                      header: true,
                      child: Text(
                        section.title,
                        style: TypeScale.of(context).title
                            .copyWith(color: palette.text),
                      ),
                    ),
                  ),
                ),
              // Each selectable where the pointer is at any zoom.
              for (final child in section.children)
                ScrolledSelection(
                  key: child.key == null ? null : ValueKey(child.key),
                  child: centered(
                    Padding(
                      padding: const EdgeInsets.only(bottom: Space.s),
                      child: child,
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Where ⌘F goes in Settings while a section with a search of its own
/// shows (Device activity's): its field, rather than Search Settings.
class SectionSearch extends ChangeNotifier {
  (FocusNode, TextEditingController)? own;

  /// [field] and [words] are where ⌘F goes from now on.
  void take({required FocusNode field, required TextEditingController words}) {
    own = (field, words);
    _changed();
  }

  /// [field]'s section is gone: Search Settings again, unless another took
  /// it since.
  void release(FocusNode field) {
    if (own?.$1 != field) return;
    own = null;
    _changed();
  }

  var _disposed = false;

  /// Told after the frame: a section takes and releases it while it's
  /// built and taken down, when Settings can't be built again.
  void _changed() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!_disposed) notifyListeners();
    });
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }

  /// The one above [context], in Settings on a Mac or an iPad.
  static SectionSearch? maybeOf(BuildContext context) =>
      context.getInheritedWidgetOfExactType<_SectionSearchScope>()?.search;
}

class _SectionSearchScope extends InheritedWidget {
  const _SectionSearchScope({required this.search, required super.child});

  final SectionSearch search;

  @override
  bool updateShouldNotify(_SectionSearchScope old) => search != old.search;
}

/// A section of Settings: its title, its [id] (as show_screen and links
/// name it: its title in lower case unless given), what's in it, its glyph,
/// a word on what it's set to (on a narrow list's row), and what search
/// finds in it.
class SettingsSection {
  SettingsSection({
    required this.title,
    required this.children,
    required this.glyph,
    String? id,
    this.summary = '',
    this.group = 0,
    this.device = false,
    this.entries = const [],
    this.items = const [],
    this.words = const [],
  }) : id = id ?? title.toLowerCase();

  final String title;
  final List<Widget> children;
  final Widget Function(Color color) glyph;

  /// As show_screen and links name it ("devices").
  final String id;

  /// What it's set to, at the end of its row in the narrow list.
  final String summary;

  /// The Claktory's sections sit in groups, a hairline apart in the list
  /// .
  final int group;

  /// This device's own section, after the Claktory's, under no heading.
  final bool device;

  /// The settings search finds in it, by label.
  final List<SettingEntry> entries;

  /// Its own things search finds (secrets, devices, providers and their
  /// accounts, computers and report types), each leading to its row.
  final List<SettingEntry> items;

  /// Words that find it, besides its title.
  final List<String> words;

  SearchableSection get searchable => SearchableSection(
    id: id,
    title: title,
    entries: entries,
    items: items,
    words: words,
  );
}

/// The sections Settings shows now, in order: the Claktory's, in
/// four groups (who you are and this Claktory; models; what agents can
/// reach; its machine and the screen), then this device's.
List<SettingsSection> settingsSectionsOf(
  BuildContext context,
  Workspace workspace,
) {
  Widget Function(Color) lucide(String icon) =>
      (color) => ExtensionGlyph(icon: icon, name: '', color: color);
  final backend = AppScope.of(context);
  final settings = workspace.settings;
  Model? model;
  for (final candidate in workspace.models) {
    if (candidate.id == settings.defaultModel) model = candidate;
  }
  const versionWords = [
    'update',
    'version',
    'upgrade',
    'App Store',
    'TestFlight',
    'Google Play',
  ];
  const quitWords = ['sleep', 'lid', 'battery', 'background'];
  return [
    SettingsSection(
      title: 'Profile',
      glyph: lucide('user'),
      summary: settings.userName,
      words: const ['name', 'photo', 'avatar'],
      entries: const [
        SettingEntry('Your name', id: 'name', words: ['first name']),
        SettingEntry('Avatar', id: 'avatar', words: ['photo', 'picture']),
      ],
      children: [
        SettingAnchor(
          id: 'name',
          child: _YourName(workspace: workspace),
        ),
        SettingAnchor(
          id: 'avatar',
          child: _Avatar(person: workspace.person),
        ),
      ],
    ),
    // Only while the backend has the account on.
    if (workspace.hasAccount() &&
        workspace.account.state !=
            ClaktoryAccountState.CLAKTORY_ACCOUNT_STATE_UNSPECIFIED)
      SettingsSection(
        title: 'Account',
        glyph: lucide('globe'),
        summary:
            workspace.account.state ==
                    ClaktoryAccountState
                        .CLAKTORY_ACCOUNT_STATE_AWAITING_APPROVAL &&
                workspace.account.switchingTo.isEmpty
            ? 'Waiting for approval'
            : workspace.account.email,
        words: const ['email', 'sign out', 'claktory.com'],
        entries: const [
          SettingEntry('Email', id: 'account-email'),
          SettingEntry('Shared with claktory.com', id: 'account-shared'),
          SettingEntry('Recovery key', id: 'account-recovery-key'),
          SettingEntry('Delete account', id: 'account-delete'),
        ],
        children: [AccountSettings(account: workspace.account)],
      ),
    SettingsSection(
      title: 'General',
      glyph: (color) => CogGlyph(color: color),
      summary: claktoryNameInSettings(backend),
      entries: [
        const SettingEntry('Claktory name', id: 'identity'),
        const SettingEntry('Color', id: 'identity'),
        const SettingEntry('Version', id: 'version', words: versionWords),
        const SettingEntry(
          'Check for updates',
          id: 'version',
          words: versionWords,
        ),
        if (workspace.keepAwake.available)
          const SettingEntry('Sleep', id: 'keep-awake', words: quitWords),
        if (workspace.backendService.canStop)
          SettingEntry(
            quitLabel(AppScope.of(context)),
            id: 'quit',
            words: quitWords,
          ),
        const SettingEntry(
          'Credit Claktory in what agents publish',
          id: 'attribution',
          words: ['Made with Claktory', 'pull requests', 'GitHub'],
        ),
        const SettingEntry(
          'Move to another computer',
          id: 'move',
          words: ['move', 'migrate', 'new computer'],
        ),
      ],
      children: [
        SettingAnchor(
          id: 'identity',
          child: ClaktoryIdentity(workspace: workspace),
        ),
        // The version, and checking for a newer one now.
        SettingAnchor(
          id: 'version',
          child: UpdateCheckRow(workspace: workspace),
        ),
        // Keeping the Mac awake while agents work, on a Mac.
        if (workspace.keepAwake.available)
          SettingAnchor(
            id: 'keep-awake',
            child: _KeepAwake(workspace: workspace),
          ),
        // What quitting the Mac app does, and turning Claktory off now,
        // where its Mac's background service runs it.
        if (workspace.backendService.canStop)
          SettingAnchor(
            id: 'quit',
            child: _Engine(workspace: workspace),
          ),
        SettingAnchor(
          id: 'attribution',
          child: _Attribution(workspace: workspace),
        ),
        // Moving this Claktory to another computer, from any device.
        SettingAnchor(
          id: 'move',
          child: MoveSettingRow(source: BackendMove(backend)),
        ),
      ],
    ),
    // What notifies the person, from a backend that has notifications.
    if (settings.hasNotifications())
      SettingsSection(
        title: 'Notifications',
        glyph: lucide('bell'),
        summary: notificationsSummary(settings.notifications),
        words: const ['alerts', 'sounds', 'push', 'quiet hours'],
        entries: const [
          SettingEntry('Notify me when', id: 'notify-when'),
          SettingEntry('Show in notifications', id: 'notify-show'),
          SettingEntry('Quiet hours', id: 'quiet-hours'),
          SettingEntry('Send a test notification', id: 'notify-test'),
        ],
        children: [NotificationSettingsView(settings: settings.notifications)],
      ),
    // Only from a backend that has checklist reminders' timing.
    if (settings.hasChecklist())
      SettingsSection(
        title: 'Checklist',
        glyph: lucide('list-checks'),
        words: const ['reminders', 'overdue'],
        entries: const [
          SettingEntry('Waiting for an agent', id: 'checklist-agent'),
          SettingEntry('Waiting for you', id: 'checklist-you'),
          SettingEntry(
            'Waiting for something outside',
            id: 'checklist-outside',
          ),
          SettingEntry('Asking you again', id: 'checklist-again'),
          SettingEntry('Overdue', id: 'checklist-overdue'),
        ],
        children: [ChecklistTimes(settings: settings.checklist)],
      ),
    SettingsSection(
      title: 'Providers',
      group: 1,
      glyph: lucide('sparkles'),
      summary: [
        for (final provider in workspace.providers)
          if (provider.accounts.isNotEmpty || provider.signedInWith.isNotEmpty)
            provider.name,
      ].join(', '),
      words: const [
        'sign in',
        'API key',
        'Claude',
        'OpenAI',
        'OpenRouter',
        'subscription',
      ],
      entries: const [SettingEntry('Add a provider', id: 'add-provider')],
      items: [
        for (final provider in workspace.providers)
          if (provider.accounts.isNotEmpty ||
              provider.signedInWith.isNotEmpty) ...[
            SettingEntry(provider.name, id: 'provider:${provider.id}'),
            for (final account in provider.accounts)
              if (account.label.isNotEmpty)
                SettingEntry(
                  account.label,
                  id: providerAccountAnchor(provider, account),
                ),
          ],
      ],
      children: [ProviderSettings(workspace: workspace)],
    ),
    SettingsSection(
      title: 'Defaults',
      group: 1,
      glyph: lucide('brain'),
      summary: model == null ? '' : modelLabel(model),
      words: const ['model', 'effort'],
      entries: const [
        SettingEntry('Model', id: 'default-model', words: ['default model']),
        SettingEntry(
          'Reasoning effort',
          id: 'default-effort',
          words: ['effort', 'thinking'],
        ),
        SettingEntry(
          'Default fallback model',
          id: 'default-fallback',
          words: ['fallback'],
        ),
        SettingEntry(
          'Summarize conversations at',
          id: 'compact-at',
          words: ['compaction', 'compact', 'context'],
        ),
        SettingEntry('Idle conversations', id: 'idle-conversations'),
      ],
      children: [_Defaults(workspace: workspace)],
    ),
    // Only where the Claktory knows voice messages.
    if (voiceKnown(workspace))
      SettingsSection(
        title: 'Voice',
        group: 1,
        glyph: lucide('mic'),
        words: const ['dictation', 'microphone', 'transcription'],
        entries: const [SettingEntry('Speech model', id: 'speech-model')],
        children: [VoiceSettings(model: workspace.speechModel)],
      ),
    SettingsSection(
      title: 'Secrets',
      group: 2,
      glyph: lucide('key-round'),
      words: const ['keys', 'passwords', 'tokens', 'vault'],
      entries: const [
        SettingEntry('Add a secret', id: 'add-secret'),
        SettingEntry('Recovery key', id: 'recovery-key'),
      ],
      items: [
        for (final secret in workspace.vault.secrets)
          if (secret.name.isNotEmpty)
            SettingEntry(secret.name, id: 'secret:${secret.name}'),
      ],
      children: const [SecretsSettings()],
    ),
    if (containmentOffered(workspace))
      SettingsSection(
        title: 'Security',
        id: securitySection,
        group: 2,
        glyph: lucide('shield'),
        words: const ['containment', 'contain', 'sandbox', 'commands'],
        entries: const [
          SettingEntry("Contain agents' commands", id: 'containment'),
        ],
        children: [
          SettingAnchor(
            id: 'containment',
            child: SecuritySettings(workspace: workspace),
          ),
        ],
      ),
    SettingsSection(
      title: 'Devices',
      group: 2,
      glyph: lucide('monitor-smartphone'),
      words: const [
        'phone',
        'iPad',
        'connect',
        'add a device',
        'remove',
        'pair',
      ],
      entries: const [
        SettingEntry(
          'Add a device',
          id: 'add-device',
          words: ['pair', 'connect'],
        ),
        SettingEntry(
          "This Claktory's key",
          id: 'claktory-key',
          words: ['key', 'id', 'identity', 'endpoint'],
        ),
        SettingEntry(
          'How devices find this Claktory',
          id: 'lookup',
          words: ['lookup', 'discovery', 'directory', 'relay', 'pkarr', 'DNS'],
        ),
      ],
      items: [
        for (final device in workspace.remote.devices)
          if (device.name.isNotEmpty)
            SettingEntry(device.name, id: 'device:${device.id}'),
      ],
      children: [DevicesSettings(workspace: workspace)],
    ),
    SettingsSection(
      title: 'Computers',
      group: 2,
      glyph: lucide('server'),
      summary: switch (workspace.computers.length) {
        0 => '',
        1 => '1 computer',
        final n => '$n computers',
      },
      words: const [
        'remote',
        'ssh',
        'Linux',
        'another computer',
        'worker',
        'machine',
      ],
      entries: const [
        SettingEntry(
          'Add a computer',
          id: 'add-computer',
          words: ['join', 'ssh'],
        ),
      ],
      items: [
        for (final computer in workspace.computers)
          if (computer.name.isNotEmpty)
            SettingEntry(computer.name, id: 'computer:${computer.id}'),
      ],
      children: [ComputersSettings(workspace: workspace)],
    ),
    // What each device did here, where the Claktory keeps it.
    if (deviceActivityAvailable(workspace))
      SettingsSection(
        title: 'Device activity',
        id: 'device-activity',
        group: 2,
        glyph: lucide('activity'),
        words: const ['activity', 'log', 'history', 'who', 'audit'],
        children: const [DeviceActivitySettings()],
      ),
    // The kinds of report pipes forward, where Claktory has them as data
    // (Workspace.report_type_rules). Its id stays "pipes", as show_screen
    // names it.
    if (reportTypesAvailable(workspace))
      SettingsSection(
        title: 'Report types',
        id: 'pipes',
        group: 2,
        glyph: (color) => PortalGlyph(color: color),
        words: const ['pipes', 'reports'],
        entries: const [SettingEntry('New report type', id: 'new-report-type')],
        items: [
          for (final type in workspace.reportSchemas)
            if (type.name.isNotEmpty)
              SettingEntry(type.name, id: 'report-type:${type.name}'),
        ],
        children: const [ReportTypesSettings()],
      ),
    // Browser control's log, only where the backend has browser control
    // (its preview).
    if (browserControlAvailable(workspace))
      SettingsSection(
        title: 'Browser',
        group: 2,
        glyph: lucide('globe'),
        words: const ['chrome', 'log'],
        entries: const [SettingEntry('Clear log', id: 'browser-log')],
        children: [BrowserLogSettings(workspace: workspace)],
      ),
    // Claktory's browser, where this Claktory has one.
    if (agentBrowserAvailable(workspace))
      SettingsSection(
        title: "Claktory's browser",
        group: 2,
        glyph: lucide('monitor'),
        words: const ['agents', 'look only'],
        entries: [
          if (workspace.hasMacBrowser())
            const SettingEntry(
              'Run on this Mac',
              id: macBrowserAnchor,
              words: ['native', 'Chrome', 'Touch ID'],
            ),
          const SettingEntry("Agents' browsers", id: 'agent-browsers'),
          const SettingEntry(
            'Email for sign-ups',
            id: signupEmailAnchor,
            words: ['signup', 'sign up', 'email', 'account', 'make accounts'],
          ),
          const SettingEntry(
            'Browser hours',
            id: 'browser-hours',
            words: ['set hours'],
          ),
          const SettingEntry('Time zone and languages', id: 'browser-locale'),
          const SettingEntry('Browser log', id: 'agent-browser-log'),
        ],
        children: [AgentBrowserSettings(workspace: workspace)],
      ),
    SettingsSection(
      title: 'Resources',
      group: 3,
      glyph: lucide('gauge'),
      words: const ['disk', 'memory', 'processor', 'CPU'],
      entries: const [
        SettingEntry('Memory', id: 'memory'),
        SettingEntry('Disk', id: 'disk'),
        SettingEntry('Processors', id: 'processors', words: ['CPU']),
        SettingEntry(
          'Keep free for build caches',
          id: 'build-cache-floor',
          words: ['disk space', 'free space', 'floor'],
        ),
        SettingEntry('Build caches', id: 'build-caches'),
      ],
      children: [_ResourceAlerts(workspace: workspace)],
    ),
    SettingsSection(
      title: 'Display',
      group: 3,
      glyph: lucide('monitor'),
      entries: [
        const SettingEntry('Panes agents can open', id: 'panes'),
        // A phone fills its screen with everything.
        if (!isPhoneLayout(context))
          const SettingEntry(
            'How windows open',
            id: 'open-filling',
            words: ['full screen', 'fill', 'pane', 'expand', 'window'],
          ),
        const SettingEntry('Highlights', id: 'highlights', words: ['glow']),
        // Focus mode is Needs you's on a wider screen: a phone has none.
        if (!isPhoneLayout(context))
          const SettingEntry(
            'Focus mode',
            id: 'focus-layout',
            words: ['list', 'conversation', 'reviews', 'requests'],
          ),
      ],
      children: [
        SettingAnchor(
          id: 'panes',
          child: _PaneCap(workspace: workspace),
        ),
        if (!isPhoneLayout(context))
          SettingAnchor(
            id: 'open-filling',
            child: OpenFillingWindowSettings(workspace: workspace),
          ),
        SettingAnchor(
          id: 'highlights',
          child: _Highlights(workspace: workspace),
        ),
        if (!isPhoneLayout(context))
          SettingAnchor(
            id: 'focus-layout',
            child: FocusLayoutSettings(workspace: workspace),
          ),
      ],
    ),
    // Keys and mouse buttons, where there are any: never on a phone.
    if (knowsShortcuts(workspace) && !isPhoneLayout(context))
      SettingsSection(
        title: 'Shortcuts',
        group: 3,
        glyph: lucide('keyboard'),
        words: const ['keyboard', 'keys', 'mouse', 'buttons'],
        entries: const [
          SettingEntry('Back', id: 'shortcut-back'),
          SettingEntry('Forward', id: 'shortcut-forward'),
        ],
        children: [ShortcutSettings(workspace: workspace)],
      ),
    // Advanced diagnostics, from a backend that records them.
    if (workspace.hasDiagnostics())
      SettingsSection(
        title: 'Advanced diagnostics',
        id: 'diagnostics',
        group: 3,
        glyph: lucide('network'),
        words: const ['logs', 'debug'],
        entries: const [
          SettingEntry('Record advanced diagnostics', id: 'record-diagnostics'),
        ],
        children: [DiagnosticsSettings(workspace: workspace)],
      ),
    _deviceSection(context, workspace),
  ];
}

/// This device's own settings, in one section named after it: what
/// only this device keeps, never the Claktory.
SettingsSection _deviceSection(BuildContext context, Workspace workspace) {
  final scope = AppScope.scope(context);
  final backend = scope.backend;
  // The Mac that runs the Claktory: its version is General's, since the
  // two update together.
  final ownMac = backend.localBackend && backend.target == null;
  // This device's own sign-in: on one whose Claktory runs elsewhere, and on
  // a Mac, which may have signed in through its own Claktory and needs its
  // email to approve what joins the account.
  final deviceAccount =
      !backend.localBackend || defaultTargetPlatform == TargetPlatform.macOS;
  final textSize = !zoomsHere && defaultTargetPlatform == TargetPlatform.iOS;
  final files = keepsFiles(backend);
  final remove = canRemoveThisMac(context);
  final version = scope.appBuild.version;
  const sizeWords = ['text size', 'font', 'bigger', 'smaller', 'scale'];
  final icon = switch (thisDeviceKind) {
    'iPhone' || 'phone' => 'smartphone',
    'iPad' || 'tablet' => 'tablet',
    _ => null,
  };
  return SettingsSection(
    title: thisDeviceTitle,
    id: 'device',
    group: 4,
    device: true,
    glyph: (color) => icon == null
        ? _ThisMacGlyph(color: color)
        : ExtensionGlyph(icon: icon, name: '', color: color),
    summary: ownMac ? '' : versionLabel(version),
    entries: [
      if (deviceAccount)
        const SettingEntry(
          'Claktory account',
          id: 'device-account',
          words: ['sign in', 'sign out', 'email', 'account'],
        ),
      if (scope.connections.orgs.all.isNotEmpty)
        SettingEntry(
          [
            for (final identity in scope.connections.orgs.all)
              identity.answer.shownName,
          ].join(', '),
          id: 'device-orgs',
          words: const ['organization', 'sign out', 'google', 'account'],
        ),
      if (!ownMac)
        const SettingEntry(
          'Version',
          id: 'app-version',
          words: [
            'update',
            'version',
            'upgrade',
            'App Store',
            'TestFlight',
            'Google Play',
          ],
        ),
      const SettingEntry(
        'Permissions',
        id: 'permissions',
        words: ['microphone', 'camera', 'notifications', 'allow', 'privacy'],
      ),
      if (zoomsHere) const SettingEntry('Zoom', id: 'zoom', words: sizeWords),
      if (textSize)
        const SettingEntry('Text size', id: 'text-size', words: sizeWords),
      const SettingEntry(
        'Recordings not sent',
        id: 'recordings',
        words: ['voice', 'recording'],
      ),
      if (files)
        const SettingEntry(
          'Saved files',
          id: 'storage',
          words: ['storage', 'cache', 'space', 'downloads', 'files'],
        ),
      if (remove)
        SettingEntry(
          'Remove Claktory from this $thisDeviceKind',
          id: 'remove',
          words: const ['uninstall', 'remove'],
        ),
    ],
    children: [
      if (deviceAccount)
        const SettingAnchor(id: 'device-account', child: DeviceAccountRow()),
      // The organizations it's in, each an account of its own.
      const SettingAnchor(id: 'device-orgs', child: OrgAccountRows()),
      if (!ownMac)
        SettingAnchor(id: 'app-version', child: _ThisAppVersion(version)),
      // What the system lets Claktory do here (permissions spec §2.1).
      const SettingAnchor(id: 'permissions', child: DevicePermissions()),
      if (zoomsHere) const SettingAnchor(id: 'zoom', child: ZoomSetting()),
      if (textSize) const SettingAnchor(id: 'text-size', child: _TextSize()),
      const SettingAnchor(id: 'recordings', child: KeptRecordings()),
      if (files) const SettingAnchor(id: 'storage', child: FileCacheSetting()),
      if (remove) const SettingAnchor(id: 'remove', child: RemoveThisMac()),
    ],
  );
}

/// A version as Settings shows it: "v0.1.23"; a dev build's, and
/// a date stamp from before numbered versions ("2026.11.18-1958"), as
/// they're stamped.
String versionLabel(String version) =>
    RegExp(r'^\d{1,3}\.\d').hasMatch(version) ? 'v$version' : version;

/// This app's own version, on a device whose Claktory runs elsewhere (a
/// phone, an iPad, a Mac used as a remote): what its store updates.
class _ThisAppVersion extends StatelessWidget {
  const _ThisAppVersion(this.version);

  final String version;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return SettingRow(
      label: 'Version',
      // With the store it came from, which updates it (ST1).
      child: Wrap(
        spacing: Space.m,
        runSpacing: Space.s,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Text(
            versionLabel(version),
            style: TypeScale.of(context).body.copyWith(
              color: palette.text,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
          const AppSourceButton(),
        ],
      ),
    );
  }
}

/// iOS has no Zoom: text follows Dynamic Type, as the HIG asks, from the
/// iPhone's or iPad's own Settings.
class _TextSize extends StatelessWidget {
  const _TextSize();

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return SettingRow(
      label: 'Text size',
      child: Text(
        "Text size follows your $thisDeviceKind's Settings → Display & "
        'Brightness → Text Size.',
        style: TypeScale.of(context).body.copyWith(color: palette.textMuted),
      ),
    );
  }
}

/// Settings on a phone: a page listing the sections under the Claktory's
/// name, then this device's row, with search at the top; each section
/// opens as a page of its own, with Back. A section a link or an agent
/// opens (show_screen) opens over the list.
class _PhoneSettings extends StatefulWidget {
  const _PhoneSettings();

  @override
  State<_PhoneSettings> createState() => _PhoneSettingsState();
}

class _PhoneSettingsState extends State<_PhoneSettings> {
  ValueNotifier<String?>? _section;
  final _query = TextEditingController();
  final _searchFocus = FocusNode(debugLabel: 'Search Settings');

  @override
  void initState() {
    super.initState();
    _query.addListener(() => setState(() {}));
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final section = AppScope.of(context).settingsSection;
    if (section == _section) return;
    _section?.removeListener(_wanted);
    _section = section..addListener(_wanted);
    _wanted();
  }

  @override
  void dispose() {
    _section?.removeListener(_wanted);
    _covered?.removeStatusListener(_coverChanged);
    _letGo?.cancel();
    _query.dispose();
    _searchFocus.dispose();
    super.dispose();
  }

  void _wanted() {
    if (_section?.value == null) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final section = _section;
      final place = section?.value;
      if (!mounted || section == null || place == null) return;
      section.value = null;
      final wanted = settingsPlaceOf(place);
      final workspace = AppScope.of(context).workspace.workspace;
      // Not in Settings now (Account while signed out, say): the list.
      if (settingsSectionsOf(
        context,
        workspace,
      ).any((s) => s.id == wanted.section)) {
        _open(wanted.section, wanted.setting);
      }
    });
    // Asked for between frames: one to run it in.
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  void _open(String id, [String setting = '', SettingsResult? from]) {
    settingsShownOf(AppScope.of(context)).value = id;
    // The page has the screen; Back finds the results as they were.
    _searchFocus.unfocus();
    final gone = PhoneRoutes.of(context)?.push<void>(
      PhoneRoute(
        id: 'settings:$id',
        builder: (context) => SettingsView(section: id, setting: setting),
      ),
    );
    if (from == null || gone == null) return;
    setState(() => _cameFrom = null);
    unawaited(
      gone.then((_) {
        if (!mounted) return;
        setState(() => _cameFrom = from);
        _uncovered();
      }),
    );
  }

  /// The result whose page was shown, selected as Back slides the results
  /// in again and a moment after, as iOS Settings has it: where you were.
  SettingsResult? _cameFrom;

  /// The page this list is on, while something is pushed over it.
  Animation<double>? _covered;

  /// Once nothing covers the list, [_cameFrom] lets go.
  void _uncovered() {
    final covered = ModalRoute.of(context)?.secondaryAnimation;
    _covered?.removeStatusListener(_coverChanged);
    _covered = covered;
    if (covered == null || covered.isDismissed) {
      _letGoSoon();
      return;
    }
    covered.addStatusListener(_coverChanged);
  }

  void _coverChanged(AnimationStatus status) {
    if (status != AnimationStatus.dismissed) return;
    _covered?.removeStatusListener(_coverChanged);
    _covered = null;
    _letGoSoon();
  }

  void _letGoSoon() {
    final shown = _cameFrom;
    _letGo?.cancel();
    _letGo = Timer(_cameFromStays, () {
      if (mounted && _cameFrom == shown) setState(() => _cameFrom = null);
    });
  }

  Timer? _letGo;

  bool _isCameFrom(SettingsResult result) {
    final from = _cameFrom;
    return from != null &&
        from.section == result.section &&
        from.setting == result.setting &&
        from.label == result.label;
  }

  /// How long the result stays selected once the results are back.
  static const _cameFromStays = Duration(milliseconds: 300);

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final scope = AppScope.scope(context);
    void close() => scope.page.value = AppPage.agent;
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): () {
          if (_query.text.isNotEmpty) {
            _query.clear();
          } else {
            close();
          }
        },
      },
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          PhoneHeader(
            leading: HeaderButton.back(onTap: close),
            title: Text(
              'Settings',
              style: PhoneType.emphasis.copyWith(color: palette.text),
            ),
          ),
          Expanded(
            child: ListenableBuilder(
              listenable: scope.backend.workspace,
              builder: (context, _) {
                final sections = settingsSectionsOf(
                  context,
                  scope.backend.workspace.workspace,
                );
                final query = _query.text.trim();
                final found = searchSettings(
                  [for (final section in sections) section.searchable],
                  query,
                  device: thisDeviceKind,
                );
                final claktory = [
                  for (final section in sections)
                    if (!section.device) section,
                ];
                // The search field at the top of the list's scroll, gone
                // as it scrolls, as iOS Settings has it.
                return ListView(
                  padding: const EdgeInsets.symmetric(vertical: Space.s),
                  children: [
                    Padding(
                      padding: const EdgeInsets.fromLTRB(
                        Touch.gutter,
                        0,
                        Touch.gutter,
                        Space.s,
                      ),
                      child: SettingsSearchField(
                        controller: _query,
                        focusNode: _searchFocus,
                        onSubmitted: () {
                          final first = found
                              .where((each) => !each.isAnswer)
                              .firstOrNull;
                          if (first != null) {
                            _open(first.section, first.setting);
                          }
                        },
                      ),
                    ),
                    if (query.isNotEmpty) ...[
                      if (found.isEmpty) SettingsNoResults(query: query),
                      for (final result in found)
                        SettingsResultRow(
                          result: result,
                          selected: _isCameFrom(result),
                          onTap: () =>
                              _open(result.section, result.setting, result),
                        ),
                    ] else ...[
                      const Padding(
                        padding: EdgeInsets.fromLTRB(
                          Touch.gutter,
                          Space.s,
                          Touch.gutter,
                          Space.xs,
                        ),
                        child: SettingsClaktoryHeading(),
                      ),
                      for (final (i, section) in claktory.indexed) ...[
                        if (i > 0 && claktory[i - 1].group != section.group)
                          Padding(
                            padding: const EdgeInsets.symmetric(
                              horizontal: Touch.gutter,
                              vertical: Space.s,
                            ),
                            child: Container(
                              height: 1,
                              color: palette.hairline,
                            ),
                          ),
                        _SectionRow(
                          section: section,
                          onTap: () => _open(section.id),
                        ),
                      ],
                      for (final section in sections)
                        if (section.device) ...[
                          const SizedBox(height: Space.l),
                          _SectionRow(
                            section: section,
                            onTap: () => _open(section.id),
                          ),
                        ],
                    ],
                  ],
                );
              },
            ),
          ),
        ],
      ),
    );
  }
}

/// A section's row in a phone's Settings: its glyph, its title, what it's
/// set to, and a chevron to its page.
class _SectionRow extends StatelessWidget {
  const _SectionRow({required this.section, required this.onTap});

  final SettingsSection section;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => SettingsSectionRow(
    key: ValueKey('settings-row:${section.id}'),
    title: section.title,
    glyph: section.glyph,
    summary: section.summary,
    list: true,
    onTap: onTap,
  );
}

/// A section of Settings as a page of its own on a phone, with Back to the
/// list; its Claktory named first when more than one is saved.
class _PhoneSettingsPage extends StatefulWidget {
  const _PhoneSettingsPage({required this.id, this.setting = ''});

  final String id;
  final String setting;

  @override
  State<_PhoneSettingsPage> createState() => _PhoneSettingsPageState();
}

class _PhoneSettingsPageState extends State<_PhoneSettingsPage> {
  final _anchors = GlobalKey<SettingAnchorsState>();

  @override
  void initState() {
    super.initState();
    SettingAnchors.revealWhenReady(_anchors, widget.setting);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final scope = AppScope.scope(context);
    void back() => PhoneRoutes.of(context)?.pop<void>();
    return CallbackShortcuts(
      bindings: {const SingleActivator(LogicalKeyboardKey.escape): back},
      child: ListenableBuilder(
        listenable: scope.backend.workspace,
        builder: (context, _) {
          SettingsSection? section;
          for (final candidate in settingsSectionsOf(
            context,
            scope.backend.workspace.workspace,
          )) {
            if (candidate.id == widget.id) section = candidate;
          }
          final claktoryLine =
              section != null &&
              !section.device &&
              _claktoriesSaved(context) > 1;
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              PhoneHeader(
                leading: HeaderButton.back(onTap: back),
                title: Text(
                  section?.title ?? '',
                  style: PhoneType.emphasis.copyWith(color: palette.text),
                ),
              ),
              Expanded(
                child: SelectableArea(
                  child: SettingAnchors(
                    key: _anchors,
                    child: _PhoneSectionList(
                      children: [
                        if (claktoryLine)
                          SettingsClaktoryLine(
                            name: claktoryNameInSettings(scope.backend),
                            color: claktoryColor(scope.backend),
                            style: PhoneType.caption.copyWith(
                              color: palette.textMuted,
                            ),
                          ),
                        ...?section?.children,
                      ],
                    ),
                  ),
                ),
              ),
            ],
          );
        },
      ),
    );
  }
}

/// A phone's section page's list.
class _PhoneSectionList extends StatefulWidget {
  const _PhoneSectionList({required this.children});

  final List<Widget> children;

  @override
  State<_PhoneSectionList> createState() => _PhoneSectionListState();
}

class _PhoneSectionListState extends State<_PhoneSectionList> {
  final _scroll = ScrollController();

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  // Every row laid out, not only those near the screen: a section has only
  // a few, and a link to one far down (the drawer's update row to Version
  // at the largest text) finds it there to scroll to.
  Widget build(BuildContext context) => SingleChildScrollView(
    controller: _scroll,
    padding: const EdgeInsets.fromLTRB(
      Touch.gutter,
      Space.l,
      Touch.gutter,
      Space.xl,
    ),
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // Each selectable where the pointer is at any zoom.
        for (final child in <Widget>[
          for (final child in widget.children) ...[
            child,
            const SizedBox(height: Space.s),
          ],
        ])
          ScrolledSelection(
            key: child.key == null ? null : ValueKey(child.key),
            child: child,
          ),
      ],
    ),
  );
}

/// Runs requests for a settings control and shows why one was refused.
mixin SettingRequests<T extends StatefulWidget> on State<T> {
  String? failure;

  /// What's wrong with what was typed, found before anything was sent: the
  /// person's to fix, so said plainly, without asking Rivet.
  String? mistake;

  void typed(String wrong) => setState(() {
    failure = null;
    mistake = wrong;
  });

  Future<void> run(Future<void> Function() request) async {
    setState(() {
      failure = null;
      mistake = null;
    });
    try {
      await request();
    } on RequestFailure catch (error) {
      if (mounted) setState(() => failure = error.message);
    }
  }

  Widget failureLine(Palette palette) => switch ((mistake, failure)) {
    (final mistake?, _) => Padding(
      padding: const EdgeInsets.only(top: Space.s),
      child: Text(
        mistake,
        style: TextStyles.caption.copyWith(color: palette.danger),
      ),
    ),
    (null, final failure?) => Padding(
      padding: const EdgeInsets.only(top: Space.s),
      child: ErrorLine(failure, about: 'In Settings:'),
    ),
    (null, null) => const SizedBox.shrink(),
  };
}

/// The model, effort and compaction threshold new agents start with. Only
/// models that can run now are offered.
class _Defaults extends StatefulWidget {
  const _Defaults({required this.workspace});

  final Workspace workspace;

  @override
  State<_Defaults> createState() => _DefaultsState();
}

class _DefaultsState extends State<_Defaults> with SettingRequests {
  final _compactAt = TextEditingController();
  var _shownCompactAt = Int64.ZERO;

  @override
  void initState() {
    super.initState();
    _syncCompactAt();
  }

  @override
  void didUpdateWidget(_Defaults old) {
    super.didUpdateWidget(old);
    _syncCompactAt();
  }

  /// Shows the backend's threshold unless the user is editing it.
  void _syncCompactAt() {
    final value = widget.workspace.settings.compactAtTokens;
    if (value == _shownCompactAt) return;
    final editing = _compactAt.text != formatTokens(_shownCompactAt);
    _shownCompactAt = value;
    if (!editing || _compactAt.text.isEmpty) {
      _compactAt.text = formatTokens(value);
    }
  }

  @override
  void dispose() {
    _compactAt.dispose();
    super.dispose();
  }

  void _update(UpdateSettings update) =>
      run(() => AppScope.of(context).updateSettings(update));

  void _saveCompactAt() {
    final tokens = parseTokens(_compactAt.text);
    if (tokens == null || tokens <= 0) {
      typed('Enter a number of tokens, like 400k.');
      return;
    }
    _update(UpdateSettings(compactAtTokens: Int64(tokens)));
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final workspace = widget.workspace;
    final settings = workspace.settings;
    Model? model;
    for (final candidate in workspace.models) {
      if (candidate.id == settings.defaultModel) model = candidate;
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Model',
          anchor: 'default-model',
          child: workspace.models.isEmpty
              // Where models come from, a link there.
              ? SettingsLink(
                  before: 'No model available. ',
                  label: 'Sign in to a provider',
                  after: '.',
                  section: 'providers',
                  style: TypeScale.of(context).body
                      .copyWith(color: palette.textMuted),
                )
              : Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    SizedBox(
                      width: controlWidth(context, 280),
                      child: ModelSelect(
                        workspace: workspace,
                        value: model?.id ?? '',
                        title: 'Default model',
                        onChanged: (id) {
                          if (id.isEmpty) return;
                          final update = UpdateSettings(defaultModel: id);
                          // Keep the effort only if the new model accepts it.
                          for (final candidate in workspace.models) {
                            if (candidate.id == id &&
                                settings.defaultEffort.isNotEmpty &&
                                !candidate.efforts.contains(
                                  settings.defaultEffort,
                                )) {
                              update.defaultEffort = '';
                            }
                          }
                          _update(update);
                        },
                      ),
                    ),
                    const SizedBox(height: Space.xs),
                    // What it changes, and what it doesn't (ST3).
                    Text(
                      'For new agents and chats. Agents you have keep their '
                      'own model.',
                      style: TypeScale.of(context).caption
                          .copyWith(color: palette.textFaint),
                    ),
                  ],
                ),
        ),
        if (model != null && model.efforts.isNotEmpty)
          SettingRow(
            label: 'Reasoning effort',
            anchor: 'default-effort',
            child: SizedBox(
              width: controlWidth(context, 280),
              child: Select(
                value: model.efforts.contains(settings.defaultEffort)
                    ? settings.defaultEffort
                    : '',
                options: [
                  if (!model.efforts.contains(settings.defaultEffort))
                    const SelectOption('', 'Not set'),
                  for (final effort in model.efforts)
                    SelectOption(effort, effort),
                ],
                onChanged: (effort) {
                  if (effort.isNotEmpty) {
                    _update(UpdateSettings(defaultEffort: effort));
                  }
                },
              ),
            ),
          ),
        if (workspace.models.isNotEmpty)
          SettingRow(
            label: 'Default fallback model',
            anchor: 'default-fallback',
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SizedBox(
                  width: controlWidth(context, 280),
                  child: ModelSelect(
                    workspace: workspace,
                    value: settings.defaultFallbackModel,
                    title: 'Default fallback model',
                    extra: const [SelectOption('', 'None')],
                    onChanged: (id) =>
                        _update(UpdateSettings(defaultFallbackModel: id)),
                  ),
                ),
                const SizedBox(height: Space.xs),
                Text(
                  'When a model declines a step for safety reasons, Claktory '
                  "tries it again on this one. An agent's settings can choose "
                  'another.',
                  style: TypeScale.of(context).caption
                      .copyWith(color: palette.textFaint),
                ),
              ],
            ),
          ),
        SettingRow(
          label: 'Summarize conversations at',
          anchor: 'compact-at',
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              _Line(
                children: [
                  SizedBox(
                    width: isPhoneLayout(context)
                        ? 120 * _textScale(context)
                        : 96 * _textScale(context),
                    child: TextField(
                      controller: _compactAt,
                      // "400k": digits first, the letters a tap away.
                      keyboardType: const TextInputType.numberWithOptions(
                        signed: true,
                      ),
                      autocorrect: false,
                      onSubmitted: (_) => _saveCompactAt(),
                    ),
                  ),
                  Text(
                    'tokens',
                    style: TypeScale.of(context).body
                        .copyWith(color: palette.textMuted),
                  ),
                  ListenableBuilder(
                    listenable: _compactAt,
                    builder: (context, _) =>
                        _compactAt.text.trim() ==
                            formatTokens(settings.compactAtTokens)
                        ? const SizedBox.shrink()
                        : Button(label: 'Save', onPressed: _saveCompactAt),
                  ),
                ],
              ),
              const SizedBox(height: Space.xs),
              Text(
                'When a conversation gets this long, older messages are '
                'summarized so the agent can keep going.',
                style: TypeScale.of(context).caption
                    .copyWith(color: palette.textFaint),
              ),
            ],
          ),
        ),
        SettingRow(
          label: 'Idle conversations',
          anchor: 'idle-conversations',
          top: true,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _Switch(
                label: 'Summarize idle conversations',
                note:
                    'When a long conversation sits idle, Claktory summarizes '
                    'it just before it stops being kept ready, so your next '
                    'message costs less.',
                value: settings.idleCompaction,
                onChanged: (on) => _update(UpdateSettings(idleCompaction: on)),
              ),
              const SizedBox(height: Space.s),
              Padding(
                padding: const EdgeInsets.only(left: Space.xl),
                child: _Switch(
                  label: 'Also after 5 minutes idle',
                  note:
                      'For conversations kept ready only 5 minutes. '
                      'Summarizes far more often.',
                  value: settings.idleCompactionShortCache,
                  onChanged: settings.idleCompaction
                      ? (on) => _update(
                          UpdateSettings(idleCompactionShortCache: on),
                        )
                      : null,
                ),
              ),
            ],
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// How long a duration of [minutes] is, in words: "15 minutes", "1 hour",
/// "2 days"; in the largest unit it divides evenly into.
String minutesLabel(int minutes) {
  String unit(int count, String one) =>
      count == 1 ? '1 $one' : '$count ${one}s';
  if (minutes > 0 && minutes % 1440 == 0) return unit(minutes ~/ 1440, 'day');
  if (minutes > 0 && minutes % 60 == 0) return unit(minutes ~/ 60, 'hour');
  return unit(minutes, 'minute');
}

/// When Claktory follows up on blocked checklist items (Settings.checklist):
/// a choice of durations for each, the one in effect added when it isn't
/// among them. The backend refuses what's out of range, and says so.
class ChecklistTimes extends StatefulWidget {
  const ChecklistTimes({super.key, required this.settings});

  final ChecklistSettings settings;

  /// The durations offered, in minutes: 15 minutes to 7 days.
  static const choices = [
    15,
    30,
    60,
    120,
    240,
    480,
    720,
    1440,
    2880,
    4320,
    10080,
  ];

  @override
  State<ChecklistTimes> createState() => _ChecklistTimesState();
}

class _ChecklistTimesState extends State<ChecklistTimes> with SettingRequests {
  // Only the field that changed: 0 leaves the others as they are.
  void _save(ChecklistSettings change) => run(
    () =>
        AppScope.of(context).updateSettings(UpdateSettings(checklist: change)),
  );

  Widget _row(
    BuildContext context,
    Palette palette, {
    required String label,
    required String anchor,
    required int minutes,
    required String note,
    required ChecklistSettings Function(int minutes) change,
  }) => SettingRow(
    label: label,
    anchor: anchor,
    child: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        SizedBox(
          width: controlWidth(context, 160),
          child: Select(
            title: label,
            value: minutes,
            options: [
              if (!ChecklistTimes.choices.contains(minutes))
                SelectOption(minutes, minutesLabel(minutes)),
              for (final choice in ChecklistTimes.choices)
                SelectOption(choice, minutesLabel(choice)),
            ],
            onChanged: (value) {
              if (value != minutes) _save(change(value));
            },
          ),
        ),
        const SizedBox(height: Space.xs),
        Text(
          note,
          style: TypeScale.of(context).caption
              .copyWith(color: palette.textFaint),
        ),
      ],
    ),
  );

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final settings = widget.settings;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.only(bottom: Space.m),
          child: Text(
            'How soon Claktory follows up on blocked checklist items.',
            style: TypeScale.of(context).caption
                .copyWith(color: palette.textMuted),
          ),
        ),
        _row(
          context,
          palette,
          label: 'Waiting for an agent',
          anchor: 'checklist-agent',
          minutes: settings.agentBlockedMinutes,
          note:
              "After this long, Claktory asks the item's agent whether it's "
              "still blocked, and keeps asking at this pace until it isn't.",
          change: (minutes) => ChecklistSettings(agentBlockedMinutes: minutes),
        ),
        _row(
          context,
          palette,
          label: 'Waiting for you',
          anchor: 'checklist-you',
          minutes: settings.personBlockedMinutes,
          note: "The same, for items waiting for your decision or for you to act.",
          change: (minutes) => ChecklistSettings(personBlockedMinutes: minutes),
        ),
        _row(
          context,
          palette,
          label: 'Waiting for something outside',
          anchor: 'checklist-outside',
          minutes: settings.externalRetryMinutes,
          note:
              "The item's agent checks again after this long, then twice as "
              'long each time, up to a day.',
          change: (minutes) => ChecklistSettings(externalRetryMinutes: minutes),
        ),
        _row(
          context,
          palette,
          label: 'Asking you again',
          anchor: 'checklist-again',
          minutes: settings.reaskMinutes,
          note:
              'If you dismiss a question about an item that still needs you, '
              'its agent can ask again after this long.',
          change: (minutes) => ChecklistSettings(reaskMinutes: minutes),
        ),
        _row(
          context,
          palette,
          label: 'Overdue',
          anchor: 'checklist-overdue',
          minutes: settings.overdueMinutes,
          note:
              'After this long, an item still blocked is raised with its '
              "agent's lead, once. Never with you.",
          change: (minutes) => ChecklistSettings(overdueMinutes: minutes),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// When the agents that hear Resources alerts are told the machine runs
/// low (memory used, a volume's free space, the processors' load), and who
/// they are.
class _ResourceAlerts extends StatefulWidget {
  const _ResourceAlerts({required this.workspace});

  final Workspace workspace;

  @override
  State<_ResourceAlerts> createState() => _ResourceAlertsState();
}

class _ResourceAlertsState extends State<_ResourceAlerts> with SettingRequests {
  void _save(UpdateSettings update) =>
      run(() => AppScope.of(context).updateSettings(update));

  void _invalid() => typed('Enter a whole number, 0 or more.');

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final settings = widget.workspace.settings;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.only(bottom: Space.m),
          child: Text(
            '${resourceAlertsWho(widget.workspace, claktoryNameInText(AppScope.of(context)))} '
            'Alert when:',
            style: TypeScale.of(context).caption
                .copyWith(color: palette.textMuted),
          ),
        ),
        _AlertsHeard(workspace: widget.workspace, save: _save),
        _Threshold(
          label: 'Memory',
          anchor: 'memory',
          parts: [(settings.ramPercent, '% used')],
          lead: 'Above',
          onInvalid: _invalid,
          onSave: (values) => _save(UpdateSettings(ramPercent: values[0])),
        ),
        _Threshold(
          label: 'Disk',
          anchor: 'disk',
          parts: [
            (settings.diskFreeGb, 'GB or'),
            (settings.diskFreePercent, '% free'),
          ],
          lead: 'Below',
          note: settings.diskFreeGb == 0 ? 'Off' : '0 GB turns it off.',
          onInvalid: _invalid,
          onSave: (values) => _save(
            UpdateSettings(diskFreeGb: values[0], diskFreePercent: values[1]),
          ),
        ),
        _Threshold(
          label: 'Processors',
          anchor: 'processors',
          parts: [(settings.cpuPercent, '% busy')],
          lead: 'Above',
          note: settings.cpuPercent == 0 ? 'Off' : '0 turns it off.',
          onInvalid: _invalid,
          onSave: (values) => _save(UpdateSettings(cpuPercent: values[0])),
        ),
        _Threshold(
          label: 'Keep free for build caches',
          anchor: 'build-cache-floor',
          parts: [(settings.buildCacheFloorGb.round(), 'GB')],
          lead: 'At least',
          note:
              'Claktory trims build caches only when less than this is '
              'free. 0 means never.',
          onInvalid: _invalid,
          onSave: (values) =>
              _save(UpdateSettings(buildCacheFloorGb: values[0].toDouble())),
        ),
        _Threshold(
          label: 'Build caches',
          anchor: 'build-caches',
          parts: [(settings.buildCacheGb.round(), 'GB each')],
          lead: 'Up to',
          note:
              'When less than the space kept free is left, Claktory trims '
              "a cache past this size while nothing's using it. 0 means "
              'never.',
          onInvalid: _invalid,
          onSave: (values) =>
              _save(UpdateSettings(buildCacheGb: values[0].toDouble())),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// The name of agent [id] in [workspace]; null when there's none.
String? _agentName(Workspace workspace, String id) {
  for (final agent in workspace.agents) {
    if (agent.id == id) return agent.name;
  }
  return null;
}

/// Who tells the person when [machine] (the Claktory's name, as in text)
/// runs low, as the backend says (Settings.resource_alert_agents: those
/// told now), or that Claktory does itself when no agent can.
String resourceAlertsWho(Workspace workspace, String machine) {
  final told = [
    for (final entry in workspace.settings.resourceAlertAgents)
      if (entry.told) ?_agentName(workspace, entry.agentId),
  ];
  return switch (told) {
    [] => 'Claktory notifies you when $machine runs low.',
    [final one] => '$one tells you when $machine runs low.',
    [...final rest, final last] =>
      '${rest.join(', ')} and $last tell you when $machine runs low.',
  };
}

/// Why a listed agent isn't told now (ResourceAlertAgent.held), in the
/// person's words; null when it is.
String? resourceAlertHeldText(Workspace workspace, ResourceAlertAgent entry) {
  if (entry.told) return null;
  final name = _agentName(workspace, entry.agentId);
  return switch (entry.held) {
    ResourceAlertHeld.RESOURCE_ALERT_HELD_RESOURCES_OFF =>
      "Resources is off for ${name ?? entry.agentId}, so it isn't told.",
    ResourceAlertHeld.RESOURCE_ALERT_HELD_ARCHIVED =>
      "${name ?? entry.agentId} is in an archived project, so it isn't told.",
    ResourceAlertHeld.RESOURCE_ALERT_HELD_NO_MODEL =>
      "${name ?? entry.agentId} has no model that can run, so it isn't told.",
    ResourceAlertHeld.RESOURCE_ALERT_HELD_NO_AGENT =>
      "An agent on this list was deleted, so it isn't told.",
    _ => null,
  };
}

/// Who hears the alerts: admin agents unless turned off, and the agents
/// the person chooses (choosing one turns Resources on for it, the
/// backend's), with a line for each that isn't told now and why.
class _AlertsHeard extends StatelessWidget {
  const _AlertsHeard({required this.workspace, required this.save});

  final Workspace workspace;
  final void Function(UpdateSettings update) save;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final settings = workspace.settings;
    final entries = settings.resourceAlertAgents;
    final admins = [
      for (final entry in entries)
        if (entry.admin) ?_agentName(workspace, entry.agentId),
    ];
    final chosen = [
      for (final entry in entries)
        if (!entry.admin) entry.agentId,
    ];
    final held = [
      for (final entry in entries) ?resourceAlertHeldText(workspace, entry),
    ];
    final caption = TypeScale.of(context).caption;
    return SettingRow(
      label: 'Who hears',
      top: true,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _Switch(
            label: 'Admin agents',
            note: admins.isEmpty
                ? ''
                : admins.length == 1
                ? admins.single
                : '${admins.sublist(0, admins.length - 1).join(', ')} and '
                      '${admins.last}',
            value: settings.resourceAlertsToAdmins,
            onChanged: (on) => save(UpdateSettings(resourceAlertsToAdmins: on)),
          ),
          const SizedBox(height: Space.m),
          AgentListField(
            label: 'Also tell',
            description: 'Choosing an agent turns Resources on for it.',
            workspace: workspace,
            chosen: chosen,
            onChanged: (ids) => save(
              UpdateSettings(resourceAlertAgents: AgentIds(agentIds: ids)),
            ),
          ),
          for (final line in held) ...[
            const SizedBox(height: Space.xs),
            Text(line, style: caption.copyWith(color: palette.textMuted)),
          ],
          if (!entries.any((entry) => entry.told)) ...[
            const SizedBox(height: Space.xs),
            Text(
              "No agent can hear the alerts now, so Claktory notifies you "
              'itself.',
              style: caption.copyWith(color: palette.textMuted),
            ),
          ],
          const SizedBox(height: Space.m),
        ],
      ),
    );
  }
}

/// One alert's threshold: "[lead] [n] unit [n] unit", each number a 56px
/// field showing the setting in effect unless it's being edited, and Save
/// while any differs.
class _Threshold extends StatefulWidget {
  const _Threshold({
    required this.label,
    required this.anchor,
    required this.parts,
    required this.lead,
    required this.onSave,
    required this.onInvalid,
    this.note = '',
  });

  final String label;
  final String anchor;

  /// Each number in effect and the words after it.
  final List<(int, String)> parts;
  final String lead;
  final String note;
  final void Function(List<int> values) onSave;

  /// A field isn't a whole number.
  final VoidCallback onInvalid;

  @override
  State<_Threshold> createState() => _ThresholdState();
}

class _ThresholdState extends State<_Threshold> {
  late final _fields = [
    for (final (value, _) in widget.parts)
      TextEditingController(text: '$value'),
  ];
  late var _shown = [for (final (value, _) in widget.parts) value];

  @override
  void didUpdateWidget(_Threshold old) {
    super.didUpdateWidget(old);
    // Show the backend's value unless the person is editing that field.
    for (var i = 0; i < _fields.length; i++) {
      final value = widget.parts[i].$1;
      if (value == _shown[i]) continue;
      final editing = _fields[i].text.trim() != '${_shown[i]}';
      if (!editing || _fields[i].text.isEmpty) _fields[i].text = '$value';
    }
    _shown = [for (final (value, _) in widget.parts) value];
  }

  @override
  void dispose() {
    for (final field in _fields) {
      field.dispose();
    }
    super.dispose();
  }

  bool get _changed => [
    for (var i = 0; i < _fields.length; i++)
      _fields[i].text.trim() != '${widget.parts[i].$1}',
  ].any((changed) => changed);

  void _save() {
    final values = [
      for (final field in _fields) int.tryParse(field.text.trim()),
    ];
    // The backend says what's out of range; this only needs numbers.
    if (values.any((value) => value == null || value < 0)) {
      widget.onInvalid();
      return;
    }
    widget.onSave([for (final value in values) value!]);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final words = TypeScale.of(context).body.copyWith(color: palette.textMuted);
    return SettingRow(
      label: widget.label,
      anchor: widget.anchor,
      child: Wrap(
        spacing: Space.s,
        runSpacing: Space.xs,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Text(widget.lead, style: words),
          for (var i = 0; i < _fields.length; i++) ...[
            SizedBox(
              // Its number whole at any text size.
              width: 56 * _textScale(context),
              child: TextField(
                controller: _fields[i],
                // Digits, with Return to save (a number pad has none).
                keyboardType: const TextInputType.numberWithOptions(
                  signed: true,
                ),
                autocorrect: false,
                onSubmitted: (_) => _save(),
              ),
            ),
            Text(widget.parts[i].$2, style: words),
          ],
          ListenableBuilder(
            listenable: Listenable.merge(_fields),
            builder: (context, _) => _changed
                ? Button(label: 'Save', onPressed: _save)
                : widget.note.isEmpty
                ? const SizedBox.shrink()
                : Text(
                    widget.note,
                    style: TypeScale.of(context).caption
                        .copyWith(color: palette.textFaint),
                  ),
          ),
        ],
      ),
    );
  }
}

/// The person's first name, which agents call them by
/// (`Settings.user_name`); asked on the first launch, changed here.
class _YourName extends StatefulWidget {
  const _YourName({required this.workspace});

  final Workspace workspace;

  @override
  State<_YourName> createState() => _YourNameState();
}

class _YourNameState extends State<_YourName> with SettingRequests {
  late final _name = TextEditingController(
    text: widget.workspace.settings.userName,
  );
  late var _shown = widget.workspace.settings.userName;

  @override
  void didUpdateWidget(_YourName old) {
    super.didUpdateWidget(old);
    // The backend's name, unless the person is editing it.
    final name = widget.workspace.settings.userName;
    if (name == _shown) return;
    if (_name.text.trim() == _shown.trim()) _name.text = name;
    _shown = name;
  }

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  void _save() {
    final name = _name.text.trim();
    if (name.isEmpty) {
      typed('Enter your first name.');
      return;
    }
    run(
      () => AppScope.of(context).updateSettings(UpdateSettings(userName: name)),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final field = TextField(
      controller: _name,
      placeholder: 'First name',
      kind: InputKind.name,
      onSubmitted: (_) => _save(),
    );
    final phone = isPhoneLayout(context);
    final note = ListenableBuilder(
      listenable: _name,
      builder: (context, _) =>
          _name.text.trim() == widget.workspace.settings.userName
          ? Text(
              'Your agents call you by it.',
              style: (phone ? PhoneType.caption : TypeScale.of(context).caption)
                  .copyWith(color: palette.textFaint),
            )
          : Align(
              alignment: AlignmentDirectional.centerStart,
              child: Button(label: 'Save', onPressed: _save),
            ),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Your name',
          child: LayoutBuilder(
            builder: (context, constraints) {
              // On a phone or in a narrow pane, the field as wide as
              // there's room for, Save or the note under it.
              if (phone ||
                  constraints.maxWidth < _besideWidth * _textScale(context)) {
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    field,
                    const SizedBox(height: Space.s),
                    note,
                  ],
                );
              }
              // Wide: Save beside the field while it's changed; else the
              // help under it, never beside.
              return ListenableBuilder(
                listenable: _name,
                builder: (context, _) =>
                    _name.text.trim() == widget.workspace.settings.userName
                    ? Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          SizedBox(width: 200, child: field),
                          const SizedBox(height: Space.xs),
                          note,
                        ],
                      )
                    : Row(
                        children: [
                          SizedBox(width: 200, child: field),
                          const SizedBox(width: Space.m),
                          note,
                        ],
                      ),
              );
            },
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// The avatar's colors as swatches, each its gradient, the chosen one
/// ringed, as the agents' colors are (ColorPicker): a finger's target on
/// a phone, wrapping onto more lines.
class _AvatarColors extends StatelessWidget {
  const _AvatarColors({
    required this.choices,
    required this.chosen,
    required this.onChanged,
  });

  final List<AvatarColors> choices;
  final int chosen;
  final ValueChanged<int> onChanged;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final phone = isPhoneLayout(context);
    // At least the platform's floor where it's used with a finger
    // (Android's 48); a Mac's and an iPad's stay as they were.
    final size = PhonePlatformPolicy.least(
      context,
      phone ? Touch.target : 26.0,
    );
    return Wrap(
      spacing: phone ? Space.xs : Space.s,
      runSpacing: phone ? Space.xs : Space.s,
      children: [
        for (final (i, choice) in choices.indexed)
          Semantics(
            key: ValueKey('avatar-color-$i'),
            button: true,
            selected: i == chosen,
            label: choice.name,
            child: Pressable(
              onTap: i == chosen ? null : () => onChanged(i),
              builder: (context, hovered) => AnimatedContainer(
                duration: Motion.fast,
                width: size,
                height: size,
                padding: EdgeInsets.all(phone ? 5 : 3),
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  border: Border.all(
                    width: 2,
                    color: i == chosen
                        ? palette.text
                        : hovered
                        ? palette.textFaint
                        : const Color(0x00000000),
                  ),
                ),
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    gradient: LinearGradient(
                      begin: Alignment.topLeft,
                      end: Alignment.bottomRight,
                      colors: [
                        hexColor(choice.from) ?? palette.textFaint,
                        hexColor(choice.to) ?? palette.textFaint,
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
      ],
    );
  }
}

/// The narrowest a name field and Save beside it share a line in;
/// narrower, Save goes under.
const _besideWidth = 360.0;

/// The person's avatar (Workspace.person): its colors to pick from
/// (Person.avatar_choices) and Shuffle, and the account they're signed in
/// as, when they are.
class _Avatar extends StatefulWidget {
  const _Avatar({required this.person});

  final Person person;

  @override
  State<_Avatar> createState() => _AvatarState();
}

class _AvatarState extends State<_Avatar> with SettingRequests {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final person = widget.person;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Avatar',
          child: Builder(
            builder: (context) {
              final avatar = PersonAvatar(person: person, size: 40);
              final shuffle = Button(
                label: 'Shuffle colors',
                onPressed: () => run(AppScope.of(context).shuffleAvatar),
              );
              final caption = Text(
                'Shows beside your messages and comments, on every device.',
                style: TypeScale.of(context).caption
                    .copyWith(color: palette.textFaint),
              );
              final colors = person.avatarChoices.isEmpty
                  ? null
                  : _AvatarColors(
                      choices: person.avatarChoices,
                      chosen: person.avatarChoice,
                      onChanged: (choice) => run(
                        () =>
                            AppScope.of(context).shuffleAvatar(choice: choice),
                      ),
                    );
              // The words under the avatar and Shuffle colors, at every
              // width (help goes under its control).
              return Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Wrap(
                    spacing: Space.m,
                    runSpacing: Space.s,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [avatar, shuffle],
                  ),
                  const SizedBox(height: Space.s),
                  caption,
                  if (colors != null) ...[
                    const SizedBox(height: Space.m),
                    colors,
                  ],
                ],
              );
            },
          ),
        ),
        if (person.email.isNotEmpty)
          SettingRow(
            label: 'Signed in as',
            child: Text(
              person.email,
              style: TypeScale.of(context).body.copyWith(color: palette.text),
            ),
          ),
        failureLine(palette),
      ],
    );
  }
}

/// Whether what changes glows (Workspace.highlights).
class _Highlights extends StatefulWidget {
  const _Highlights({required this.workspace});

  final Workspace workspace;

  @override
  State<_Highlights> createState() => _HighlightsState();
}

class _HighlightsState extends State<_Highlights> with SettingRequests {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final on = widget.workspace.highlights;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Highlights',
          child: ToggleTap(
            value: on,
            onChanged: (value) =>
                run(() => AppScope.of(context).setHighlights(value)),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: Toggle(
                    value: on,
                    label: 'Highlights',
                    onChanged: (value) =>
                        run(() => AppScope.of(context).setHighlights(value)),
                  ),
                ),
                const SizedBox(width: Space.m),
                Expanded(
                  child: Text(
                    'A soft glow on what changes: new agents, projects and '
                    'folders, checklist updates, messages between agents, '
                    'and what an agent points out to you.',
                    style: TypeScale.of(context).caption
                        .copyWith(color: palette.textMuted),
                  ),
                ),
              ],
            ),
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// The words beside General's switch for this computer's own Claktory, at
/// [stage] (null where nothing sets it up here). Once it's off, the last
/// snapshot still says it was stopping: off wins.
String engineSwitchLabel(SetupStage? stage, {required bool stopping}) =>
    switch (stage) {
      SetupStage.stopped => 'Turned off',
      SetupStage.starting => 'Starting…',
      _ => stopping ? 'Stopping…' : 'Running',
    };

/// General's quit setting, named after its computer when shown on another
/// device: "When you quit Claktory on Mac Studio"; on that Mac,
/// "When you quit Claktory".
String quitLabel(Backend backend) {
  final computer = claktoryNameInText(backend);
  if (backend.target == null &&
      defaultTargetPlatform == TargetPlatform.windows) {
    return 'When you close Claktory';
  }
  return backend.target == null || computer == 'this Mac'
      ? 'When you quit Claktory'
      : 'When you quit Claktory on $computer';
}

/// What happens to Claktory on its Mac when the Mac app quits, and the
/// switch that turns it off now: where its Mac's
/// background service runs it (BackendService.can_stop). The choice from
/// any device; the switch only in the app on that Mac, since only it can
/// turn Claktory on again.
class _Engine extends StatefulWidget {
  const _Engine({required this.workspace});

  final Workspace workspace;

  @override
  State<_Engine> createState() => _EngineState();
}

class _EngineState extends State<_Engine> with SettingRequests {
  Future<void> _turnOff() async {
    final backend = AppScope.of(context);
    final sure = await showActions<bool>(
      context,
      title: 'Turn off Claktory?',
      message: stopEngineMessage,
      actions: const [SheetAction('Turn off', true, destructive: true)],
    );
    if (sure != true || !mounted) return;
    await run(() => backend.stopEngine(quitting: false));
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final service = widget.workspace.backendService;
    final mode =
        widget.workspace.settings.whenAppQuits == QuitMode.QUIT_MODE_STOP
        ? QuitMode.QUIT_MODE_STOP
        : QuitMode.QUIT_MODE_KEEP_RUNNING;
    final backend = AppScope.of(context);
    final here =
        backend.target == null &&
        (defaultTargetPlatform == TargetPlatform.macOS ||
            defaultTargetPlatform == TargetPlatform.windows);
    final label = quitLabel(backend);
    final setup = here ? SetupScope.of(context) : null;
    final signIn = defaultTargetPlatform == TargetPlatform.windows
        ? setup
        : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: label,
          top: true,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Select<QuitMode>(
                title: label,
                value: mode,
                options: const [
                  SelectOption(
                    QuitMode.QUIT_MODE_KEEP_RUNNING,
                    keepRunningLabel,
                  ),
                  SelectOption(QuitMode.QUIT_MODE_STOP, stopAgentsLabel),
                ],
                onChanged: (chosen) => run(
                  () => backend.updateSettings(
                    UpdateSettings(whenAppQuits: chosen),
                  ),
                ),
              ),
              const SizedBox(height: Space.xs),
              Text(
                quitModeNote(
                  mode,
                  startsAtSignIn: signIn?.startsAtSignIn ?? true,
                ),
                style: type.caption.copyWith(color: palette.textFaint),
              ),
            ],
          ),
        ),
        if (here)
          SettingRow(
            label: 'Claktory on $thisComputer',
            top: true,
            child: _Switch(
              label: engineSwitchLabel(
                setup?.stage,
                stopping: service.stopping,
              ),
              note:
                  'Turn it off to stop your agents now. They carry on where '
                  'they left off when you turn it on again.',
              value: switch (setup?.stage) {
                SetupStage.stopped => false,
                SetupStage.starting => true,
                _ => !service.stopping,
              },
              // Off or starting, the step over the window starts it.
              onChanged:
                  setup?.stage == SetupStage.stopped ||
                      setup?.stage == SetupStage.starting ||
                      service.stopping
                  ? null
                  : (on) {
                      if (!on) unawaited(_turnOff());
                    },
            ),
          ),
        if (signIn?.startsAtSignIn case final starts?)
          SettingRow(
            label: 'When you sign in to Windows',
            child: _Switch(
              label: 'Start Claktory',
              note: starts
                  ? 'Your agents start working as soon as you sign in to Windows.'
                  : 'After you sign in to Windows, open Claktory to start your '
                        'agents.',
              value: starts,
              onChanged: signIn!.changingSignIn
                  ? null
                  : (on) => run(() async {
                      final refused = await signIn.setStartsAtSignIn(on);
                      if (refused != null) throw RequestFailure(refused);
                    }),
            ),
          ),
        failureLine(palette),
      ],
    );
  }
}

/// The choices for what quitting the Mac app does, in
/// Settings and the first launch's question.
const keepRunningLabel = 'Keep agents running';
const stopAgentsLabel = 'Stop agents';

/// What [mode] means, under its choice. On Windows the app is closed, not
/// quit, and the person signs in to Windows.
/// [startsAtSignIn] false: on Windows, the person chose it doesn't start
/// when they sign in.
String quitModeNote(QuitMode mode, {bool startsAtSignIn = true}) {
  if (defaultTargetPlatform == TargetPlatform.windows) {
    if (mode == QuitMode.QUIT_MODE_STOP) {
      return 'Closing Claktory stops your agents, and opening it starts them '
          'again where they left off. Nothing runs while it’s closed, even '
          'after you sign in to Windows.';
    }
    return startsAtSignIn
        ? 'Your agents keep working after you close Claktory, and it starts '
              'by itself when you sign in to Windows.'
        : 'Your agents keep working after you close Claktory. After you '
              'restart this PC, open Claktory to start them again.';
  }
  return mode == QuitMode.QUIT_MODE_STOP
      ? 'Quitting stops your agents, and opening Claktory starts them again '
            'where they left off. Nothing runs while it’s closed, even after '
            'you log in.'
      : 'Your agents keep working after you quit, and Claktory starts by '
            'itself when you log in.';
}

/// What turning Claktory off means, before it's done.
String get stopEngineMessage =>
    'Your agents stop where they are and carry on when you turn Claktory '
    'on again. Until then, nothing runs on $thisComputer.';

/// Keeping the Mac Claktory runs on awake while agents work
/// (Workspace.keep_awake): off unless the person says yes. On a laptop the
/// note says it uses battery and the lid still sleeps it; while it's held,
/// a line says so.
class _KeepAwake extends StatefulWidget {
  const _KeepAwake({required this.workspace});

  final Workspace workspace;

  @override
  State<_KeepAwake> createState() => _KeepAwakeState();
}

class _KeepAwakeState extends State<_KeepAwake> with SettingRequests {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final keep = widget.workspace.keepAwake;
    final backend = AppScope.of(context);
    // Whether it's plugged in is known only while agents work (O1).
    final working = widget.workspace.agents.any(
      (agent) => agent.status == AgentStatus.AGENT_STATUS_WORKING,
    );
    final status = !keep.on
        ? null
        : keep.holding
        ? keepAwakeHolding(backend)
        : keep.laptop && !keep.pluggedIn && working
        ? keepAwakeOnBattery(backend)
        : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Sleep',
          top: true,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _Switch(
                label: keepAwakeLabel(AppScope.of(context)),
                note: keep.laptop ? keepAwakeNote : '',
                value: keep.on,
                onChanged: (on) =>
                    run(() => AppScope.of(context).setKeepAwake(on)),
              ),
              if (status != null) ...[
                const SizedBox(height: Space.xs),
                Padding(
                  padding: const EdgeInsets.only(left: 28 + Space.m),
                  child: Text(
                    status,
                    style: TypeScale.of(context).caption.copyWith(
                      color: keep.holding ? palette.signal : palette.textMuted,
                    ),
                  ),
                ),
              ],
              // With the lid closed too: its own switch, its own question,
              // never bundled with this one.
              if (LidClosedSetting.offered(keep)) ...[
                const SizedBox(height: Space.l),
                LidClosedSetting(keep: keep),
              ],
            ],
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// Whether agents end what they publish on GitHub and similar sites with
/// "Made with Claktory" (Workspace.attribution). Each agent follows it from
/// its next conversation, which the row says once it's changed here.
class _Attribution extends StatefulWidget {
  const _Attribution({required this.workspace});

  final Workspace workspace;

  @override
  State<_Attribution> createState() => _AttributionState();
}

class _AttributionState extends State<_Attribution> with SettingRequests {
  var _changed = false;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Made with Claktory',
          top: true,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _Switch(
                label: 'Credit Claktory in what agents publish',
                note:
                    'Pull requests, issues, comments and release notes your '
                    'agents write on GitHub and similar sites end with '
                    '“Made with Claktory”.',
                value: widget.workspace.attribution,
                onChanged: (on) {
                  setState(() => _changed = true);
                  run(() => AppScope.of(context).setAttribution(on));
                },
              ),
              if (_changed) ...[
                const SizedBox(height: Space.xs),
                Padding(
                  padding: const EdgeInsets.only(left: 28 + Space.m),
                  child: Text(
                    'Agents follow this from their next conversation.',
                    key: const ValueKey('attribution-next'),
                    style: TypeScale.of(context).caption
                        .copyWith(color: palette.textMuted),
                  ),
                ),
              ],
            ],
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// Keeping a laptop's agents working with its lid closed (lid_closed.dart):
/// on a laptop that can (KeepAwake.lid_closed_available). Turning it on
/// asks first, on the device turning it on: only the Mac itself for a
/// Mac's, any device for a Linux laptop's; off works anywhere. Its line says
/// where it stands; STUCK (the Mac can't sleep with its lid closed although
/// Claktory isn't keeping it awake) shows even where the switch doesn't,
/// with what fixes it.
class LidClosedSetting extends StatefulWidget {
  const LidClosedSetting({super.key, required this.keep});

  final KeepAwake keep;

  /// Shown at all: a laptop that can, or one that's stuck.
  static bool offered(KeepAwake keep) =>
      keep.lidClosed == LidClosedState.LID_CLOSED_STUCK ||
      (keep.laptop && keep.lidClosedAvailable);

  @override
  State<LidClosedSetting> createState() => _LidClosedSettingState();
}

class _LidClosedSettingState extends State<LidClosedSetting>
    with SettingRequests {
  late final Backend _backend = AppScope.of(context);

  void _turn(bool on) => on
      ? unawaited(askLidClosed(context, _backend))
      : unawaited(run(() => _backend.setLidClosed(on: false)));

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final keep = widget.keep;
    final stuck = keep.lidClosed == LidClosedState.LID_CLOSED_STUCK;
    final on = lidClosedTurnedOn(keep);
    // Shown where it can be turned on, and wherever it's on, so off is
    // always there.
    final switchShown = (keep.laptop && keep.lidClosedAvailable) || on;
    final here = lidClosedHere(_backend);
    final status = lidClosedStatus(_backend, keep);
    const indent = EdgeInsets.only(left: 28 + Space.m);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (switchShown)
          _Switch(
            label: lidClosedLabel,
            note: here || on ? lidClosedNote : lidClosedFromMac,
            value: on,
            // Turned on only where lidClosedHere; off from anywhere.
            onChanged: !here && !on ? null : _turn,
          ),
        if (status != null && !stuck) ...[
          const SizedBox(height: Space.xs),
          Padding(
            padding: indent,
            child: Text(
              status.text,
              style: TypeScale.of(context).caption.copyWith(
                color: status.failed
                    ? palette.danger
                    : status.holding
                    ? palette.signal
                    : palette.textMuted,
              ),
            ),
          ),
        ],
        if (stuck) ...[
          if (switchShown) const SizedBox(height: Space.s),
          Padding(
            padding: switchShown ? indent : EdgeInsets.zero,
            child: LidClosedStuck(keep: keep),
          ),
        ],
        if (failure != null || mistake != null)
          Padding(padding: indent, child: failureLine(palette)),
      ],
    );
  }
}

/// The most panes agents can open beside a conversation, counting every
/// pane but the conversation, whoever opened it; past it, an agent's show
/// replaces the pane open longest, never an expanded one. The person's own
/// opens aren't held to it.
class _PaneCap extends StatefulWidget {
  const _PaneCap({required this.workspace});

  final Workspace workspace;

  /// The choices: the backend takes 1 to 11.
  static const choices = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

  @override
  State<_PaneCap> createState() => _PaneCapState();
}

class _PaneCapState extends State<_PaneCap> with SettingRequests {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final cap = widget.workspace.settings.maxOpenPanes;
    // 0: a Claktory from before the setting, which has no limit to change.
    if (cap == 0) return const SizedBox.shrink();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Panes agents can open',
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: 120,
                child: Select<int>(
                  value: cap.clamp(
                    _PaneCap.choices.first,
                    _PaneCap.choices.last,
                  ),
                  options: [
                    for (final count in _PaneCap.choices)
                      SelectOption(count, '$count'),
                  ],
                  onChanged: (count) => run(
                    () => AppScope.of(context)
                        .updateSettings(UpdateSettings(maxOpenPanes: count)),
                  ),
                ),
              ),
              const SizedBox(width: Space.m),
              Expanded(
                child: Text(
                  'Once this many panes are open beside a conversation, '
                  'counting Settings, the Map and files, an agent that shows '
                  "you something new replaces the one that's been open "
                  "longest, never one you've expanded. You can always open "
                  'more yourself.',
                  style: TypeScale.of(context).caption
                      .copyWith(color: palette.textMuted),
                ),
              ),
            ],
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// A switch with its label and a note under it.
/// A switch with its label and note, as Settings' sections show them.
typedef SettingSwitch = _Switch;

class _Switch extends StatelessWidget {
  const _Switch({
    required this.label,
    required this.note,
    required this.value,
    required this.onChanged,
  });

  final String label;
  final String note;
  final bool value;

  /// Null when it can't be changed now.
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final enabled = onChanged != null;
    return ToggleTap(
      value: value,
      onChanged: onChanged,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Toggle(value: value, label: label, onChanged: onChanged),
          ),
          const SizedBox(width: Space.m),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  label,
                  style: TypeScale.of(context).body.copyWith(
                    color: enabled ? palette.text : palette.textFaint,
                  ),
                ),
                if (note.isNotEmpty) ...[
                  const SizedBox(height: 2),
                  Text(
                    note,
                    style: TypeScale.of(context).caption
                        .copyWith(color: palette.textMuted),
                  ),
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class SettingRow extends StatelessWidget {
  const SettingRow({
    super.key,
    required this.label,
    required this.child,
    this.top = false,
    this.anchor = '',
  });

  final String label;
  final Widget child;

  /// The id a link or a search result goes to it by ([SettingAnchor]);
  /// empty for none.
  final String anchor;

  /// The label at the top of a tall control (a paragraph, switches with
  /// notes) rather than beside its middle.
  final bool top;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final row = LayoutBuilder(
      builder: (context, constraints) => _build(context, palette, constraints),
    );
    return anchor.isEmpty ? row : SettingAnchor(id: anchor, child: row);
  }

  Widget _build(
    BuildContext context,
    Palette palette,
    BoxConstraints constraints,
  ) {
    // On a phone, or in a narrow pane beside a conversation, or one that
    // larger text makes narrow: what's narrow grows with the text, so a
    // word never has to break in the label's column.
    final scale = _textScale(context);
    if (isPhoneLayout(context) || constraints.maxWidth < 440 * scale) {
      // No room beside it: the label over the control.
      return Padding(
        padding: const EdgeInsets.only(bottom: Space.m),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              label,
              style: TypeScale.of(context).body
                  .copyWith(color: palette.textMuted),
            ),
            const SizedBox(height: Space.xs),
            Align(alignment: Alignment.centerLeft, child: child),
          ],
        ),
      );
    }
    // The label on the control's first line: a field's text, a button's
    // word, a paragraph's first line, never the middle of the control and
    // the help under it. Beside a control with no text (a switch),
    // both start at the top.
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.m),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.baseline,
        textBaseline: TextBaseline.alphabetic,
        children: [
          SizedBox(
            width: 160 * scale,
            child: Text(
              label,
              style: TypeScale.of(context).body
                  .copyWith(color: palette.textMuted),
            ),
          ),
          Expanded(
            child: Align(
              alignment: AlignmentDirectional.topStart,
              heightFactor: 1,
              child: child,
            ),
          ),
        ],
      ),
    );
  }
}

/// How much larger than standard the person reads text, never less than 1:
/// Settings' rows put things beside each other only when the room left is
/// as wide, at that size, as it is at the standard one.
double _textScale(BuildContext context) {
  final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
  return scale < 1 ? 1 : scale;
}

/// How wide a control in Settings is: [width] on a Mac, grown with a
/// larger text size (an iPad's) so what it holds fits; the screen's width
/// on a phone.
double controlWidth(BuildContext context, double width) =>
    isPhoneLayout(context) ? double.infinity : width * _textScale(context);

/// Controls in a line: a field, its unit, Save, with [Space.s] between
/// them and on a Mac [Space.m] before the last. They wrap onto more lines
/// when they don't fit: on a phone, at a larger text size, or in a narrow
/// pane.
class _Line extends StatelessWidget {
  const _Line({required this.children});

  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final roomy = !isPhoneLayout(context) && _textScale(context) <= 1;
    return Wrap(
      spacing: Space.s,
      runSpacing: Space.s,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        for (final (i, child) in children.indexed)
          if (roomy && i > 0 && i == children.length - 1)
            Padding(
              padding: const EdgeInsets.only(left: Space.m - Space.s),
              child: child,
            )
          else
            child,
      ],
    );
  }
}

/// A model's display name, falling back to its id.
String modelLabel(Model model) => model.name.isEmpty ? model.id : model.name;

/// "400k", "400000", "1.2M" or "400 000" → tokens; null if it isn't a count.
int? parseTokens(String text) {
  var value = text.trim().replaceAll(RegExp(r'[\s,_]'), '').toLowerCase();
  var scale = 1;
  if (value.endsWith('k')) {
    scale = 1000;
    value = value.substring(0, value.length - 1);
  } else if (value.endsWith('m')) {
    scale = 1000000;
    value = value.substring(0, value.length - 1);
  }
  final number = double.tryParse(value);
  if (number == null || number.isNaN || number.isInfinite) return null;
  return (number * scale).round();
}

/// This Mac's section glyph: a monitor on a Mac Studio, iMac or Mac mini,
/// a laptop otherwise, as its tile in the rail. The kind is worked out
/// once and kept, so the glyph doesn't flicker when the section is drawn
/// again; a laptop until it's known.
class _ThisMacGlyph extends StatefulWidget {
  const _ThisMacGlyph({required this.color});

  final Color color;

  @override
  State<_ThisMacGlyph> createState() => _ThisMacGlyphState();
}

class _ThisMacGlyphState extends State<_ThisMacGlyph> {
  // The last answer and the future it came from: a test that sets another
  // kind gives a new future, worked out again.
  static Future<DeviceKind>? _of;
  static DeviceKind? _known;

  @override
  void initState() {
    super.initState();
    final kind = thisDeviceKindForHello();
    if (identical(kind, _of)) return;
    _of = kind;
    _known = null;
    kind.then((value) {
      if (!identical(kind, _of)) return;
      _known = value;
      if (mounted) setState(() {});
    });
  }

  @override
  Widget build(BuildContext context) => ExtensionGlyph(
    icon: _known == DeviceKind.DEVICE_KIND_DESKTOP
        ? 'monitor'
        : 'laptop-minimal',
    name: '',
    color: widget.color,
  );
}
