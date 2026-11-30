import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart'
    show kBackMouseButton, kForwardMouseButton;
import 'package:flutter/services.dart';

import 'protocol/factory/v1/factory.pb.dart' show ShortcutBinding, Workspace;

/// Keyboard shortcuts and mouse buttons for the app's actions, as the
/// backend keeps them (`Workspace.shortcuts`, config.json's "shortcuts"):
/// the same on every device. A binding's keys are modifiers then one key,
/// joined with "+" ("Primary+[", "Alt+ArrowLeft"), or a mouse button alone
/// ("MouseBack"); Primary is ⌘ on a Mac and an iPad, Ctrl elsewhere.

/// One binding: its keys, and the systems it's for (none: all of them).
typedef KeyBinding = ({String keys, List<String> platforms});

/// The actions there are, as the backend names them.
enum ShortcutAction {
  back('back', 'Back'),
  forward('forward', 'Forward'),
  checklistLayout(
    'checklist_layout',
    'Show the checklist as a list or a board',
  );

  const ShortcutAction(this.id, this.label);

  final String id;
  final String label;
}

/// What each action has unless the person changed it: what a backend from
/// before shortcuts goes by.
const defaultBindings = <ShortcutAction, List<KeyBinding>>{
  ShortcutAction.back: [
    (keys: 'MouseBack', platforms: []),
    (keys: 'Primary+[', platforms: []),
    (keys: 'Alt+ArrowLeft', platforms: ['windows', 'linux']),
  ],
  ShortcutAction.forward: [
    (keys: 'MouseForward', platforms: []),
    (keys: 'Primary+]', platforms: []),
    (keys: 'Alt+ArrowRight', platforms: ['windows', 'linux']),
  ],
  ShortcutAction.checklistLayout: [(keys: 'Primary+b', platforms: [])],
};

/// This system as bindings name it: "macos", "windows", "linux" or
/// "ipados"; empty where shortcuts don't apply (a phone).
String get shortcutPlatform => switch (defaultTargetPlatform) {
  TargetPlatform.macOS => 'macos',
  TargetPlatform.windows => 'windows',
  TargetPlatform.linux => 'linux',
  TargetPlatform.iOS => 'ipados',
  _ => '',
};

/// Whether ⌘ is the primary modifier here, as on a Mac and an iPad.
bool get _primaryIsMeta =>
    defaultTargetPlatform == TargetPlatform.macOS ||
    defaultTargetPlatform == TargetPlatform.iOS;

/// Whether [binding] applies on this system.
bool appliesHere(KeyBinding binding) =>
    binding.platforms.isEmpty || binding.platforms.contains(shortcutPlatform);

const _modifiers = ['Primary', 'Control', 'Alt', 'Shift', 'Meta'];

/// The keys named as KeyboardEvent.key names them.
final _named = <String, LogicalKeyboardKey>{
  'ArrowLeft': LogicalKeyboardKey.arrowLeft,
  'ArrowRight': LogicalKeyboardKey.arrowRight,
  'ArrowUp': LogicalKeyboardKey.arrowUp,
  'ArrowDown': LogicalKeyboardKey.arrowDown,
  'Home': LogicalKeyboardKey.home,
  'End': LogicalKeyboardKey.end,
  'PageUp': LogicalKeyboardKey.pageUp,
  'PageDown': LogicalKeyboardKey.pageDown,
  'Escape': LogicalKeyboardKey.escape,
  'Enter': LogicalKeyboardKey.enter,
  'Tab': LogicalKeyboardKey.tab,
  'Backspace': LogicalKeyboardKey.backspace,
  'Delete': LogicalKeyboardKey.delete,
  'Insert': LogicalKeyboardKey.insert,
  'Space': LogicalKeyboardKey.space,
  'BrowserBack': LogicalKeyboardKey.browserBack,
  'BrowserForward': LogicalKeyboardKey.browserForward,
  'F1': LogicalKeyboardKey.f1,
  'F2': LogicalKeyboardKey.f2,
  'F3': LogicalKeyboardKey.f3,
  'F4': LogicalKeyboardKey.f4,
  'F5': LogicalKeyboardKey.f5,
  'F6': LogicalKeyboardKey.f6,
  'F7': LogicalKeyboardKey.f7,
  'F8': LogicalKeyboardKey.f8,
  'F9': LogicalKeyboardKey.f9,
  'F10': LogicalKeyboardKey.f10,
  'F11': LogicalKeyboardKey.f11,
  'F12': LogicalKeyboardKey.f12,
  'F13': LogicalKeyboardKey.f13,
  'F14': LogicalKeyboardKey.f14,
  'F15': LogicalKeyboardKey.f15,
  'F16': LogicalKeyboardKey.f16,
  'F17': LogicalKeyboardKey.f17,
  'F18': LogicalKeyboardKey.f18,
  'F19': LogicalKeyboardKey.f19,
  'F20': LogicalKeyboardKey.f20,
  'F21': LogicalKeyboardKey.f21,
  'F22': LogicalKeyboardKey.f22,
  'F23': LogicalKeyboardKey.f23,
  'F24': LogicalKeyboardKey.f24,
};

/// [keys] as modifiers and one key; null for a mouse button.
({Set<String> modifiers, String key})? _chord(String keys) {
  if (keys == 'MouseBack' || keys == 'MouseForward') return null;
  final parts = keys.split('+');
  // "Primary++" can't be written: "+" is Plus.
  final key = parts.last == 'Plus' ? '+' : parts.last;
  return (modifiers: parts.sublist(0, parts.length - 1).toSet(), key: key);
}

/// The modifiers [keyboard] holds now, as bindings name them, Primary
/// for ⌘ on a Mac and an iPad, Ctrl elsewhere.
Set<String> _held(HardwareKeyboard keyboard) => {
  if (keyboard.isMetaPressed) _primaryIsMeta ? 'Primary' : 'Meta',
  if (keyboard.isControlPressed) _primaryIsMeta ? 'Control' : 'Primary',
  if (keyboard.isAltPressed) 'Alt',
  if (keyboard.isShiftPressed) 'Shift',
};

/// The key [key] is, as a binding names it: its name, or the character it
/// types, letters in lower case; null for a modifier.
String? keyName(LogicalKeyboardKey key) {
  for (final MapEntry(key: name, value: named) in _named.entries) {
    if (named == key) return name;
  }
  if (_isModifier(key)) return null;
  final label = key.keyLabel;
  if (label.isEmpty || label.length > 1) return null;
  return label.toLowerCase();
}

bool _isModifier(LogicalKeyboardKey key) =>
    LogicalKeyboardKey.collapseSynonyms({key}).any(
      (key) => {
        LogicalKeyboardKey.meta,
        LogicalKeyboardKey.control,
        LogicalKeyboardKey.alt,
        LogicalKeyboardKey.shift,
        LogicalKeyboardKey.capsLock,
        LogicalKeyboardKey.fn,
      }.contains(key),
    );

/// Whether [event], with what [keyboard] holds, is [binding]'s keys.
bool matchesKey(KeyBinding binding, KeyEvent event, HardwareKeyboard keyboard) {
  if (event is! KeyDownEvent || !appliesHere(binding)) return false;
  final chord = _chord(binding.keys);
  if (chord == null) return false;
  final name = keyName(event.logicalKey);
  if (name == null) return false;
  final wanted = chord.key.length == 1 ? chord.key.toLowerCase() : chord.key;
  return name == wanted && setEquals(_held(keyboard), chord.modifiers);
}

/// Whether pressing [buttons] is [binding]'s mouse button.
bool matchesMouse(KeyBinding binding, int buttons) {
  if (!appliesHere(binding)) return false;
  return switch (binding.keys) {
    'MouseBack' => buttons & kBackMouseButton != 0,
    'MouseForward' => buttons & kForwardMouseButton != 0,
    _ => false,
  };
}

/// [event] as a binding's keys, to record it: null for a modifier alone or
/// a key no binding can name.
String? keysOf(KeyEvent event, HardwareKeyboard keyboard) {
  if (event is! KeyDownEvent) return null;
  final name = keyName(event.logicalKey);
  if (name == null) return null;
  final held = _held(keyboard);
  return [
    for (final modifier in _modifiers)
      if (held.contains(modifier)) modifier,
    name == '+' ? 'Plus' : name,
  ].join('+');
}

/// [keys] as people read them here: "⌘[" on a Mac, "Ctrl+[" elsewhere,
/// 'Mouse Back button'.
String keysLabel(String keys) {
  switch (keys) {
    case 'MouseBack':
      return 'Mouse Back button';
    case 'MouseForward':
      return 'Mouse Forward button';
  }
  final chord = _chord(keys);
  if (chord == null) return keys;
  final mac = _primaryIsMeta;
  String modifier(String name) => switch (name) {
    'Primary' => mac ? '⌘' : 'Ctrl',
    'Control' => mac ? '⌃' : 'Ctrl',
    'Alt' => mac ? '⌥' : 'Alt',
    'Shift' => mac ? '⇧' : 'Shift',
    'Meta' => mac ? '⌘' : 'Win',
    _ => name,
  };
  String key(String name) => switch (name) {
    'ArrowLeft' => '←',
    'ArrowRight' => '→',
    'ArrowUp' => '↑',
    'ArrowDown' => '↓',
    'BrowserBack' => 'Browser Back',
    'BrowserForward' => 'Browser Forward',
    final name when name.length == 1 => name.toUpperCase(),
    final name => name,
  };
  final held = [
    // As each system orders them: ⌃⌥⇧⌘ on a Mac.
    for (final name
        in mac
            ? const ['Control', 'Alt', 'Shift', 'Primary', 'Meta']
            : const ['Primary', 'Control', 'Meta', 'Alt', 'Shift'])
      if (chord.modifiers.contains(name)) modifier(name),
  ];
  return mac
      ? '${held.join()}${key(chord.key)}'
      : [...held, key(chord.key)].join('+');
}

/// The backend's words about [keys] (a refusal, say), with each of [keys]
/// as people read them here: "⌘]" for "Primary+]", and on a Mac or an iPad
/// ⌘ and ⌃ for the modifiers it names Primary and Control.
String inKeysHere(String text, Iterable<String> keys) {
  var out = text;
  for (final each in {
    ...keys,
  }.toList()..sort((a, b) => b.length.compareTo(a.length))) {
    out = out
        .replaceAll('"$each"', keysLabel(each))
        .replaceAll(each, keysLabel(each));
  }
  if (_primaryIsMeta) {
    out = out
        .replaceAll(RegExp(r'\bPrimary\b'), '⌘')
        .replaceAll(RegExp(r'\bControl\b'), '⌃');
  }
  return out;
}

/// An action's bindings as its Claktory says them: those in effect, the
/// defaults Restore defaults puts back, and whether they're the person's.
typedef ShortcutState = ({
  List<KeyBinding> bindings,
  List<KeyBinding> defaults,
  bool changed,
});

/// [action] on [workspace]'s Claktory; the defaults from one before
/// shortcuts.
ShortcutState shortcutIn(Workspace workspace, ShortcutAction action) {
  KeyBinding of(ShortcutBinding binding) =>
      (keys: binding.keys, platforms: List.unmodifiable(binding.platforms));
  for (final shortcut in workspace.shortcuts) {
    if (shortcut.action != action.id) continue;
    return (
      bindings: [for (final b in shortcut.bindings) of(b)],
      defaults: [for (final b in shortcut.defaults) of(b)],
      changed: shortcut.changed,
    );
  }
  return (
    bindings: defaultBindings[action]!,
    defaults: defaultBindings[action]!,
    changed: false,
  );
}

/// Whether [workspace]'s Claktory keeps shortcuts, so they can be changed.
bool knowsShortcuts(Workspace workspace) => workspace.shortcuts.isNotEmpty;

/// [action]'s bindings in effect on [workspace]'s Claktory.
List<KeyBinding> bindingsIn(Workspace workspace, ShortcutAction action) =>
    shortcutIn(workspace, action).bindings;

/// [binding] as the protocol sends it.
ShortcutBinding toProto(KeyBinding binding) =>
    ShortcutBinding(keys: binding.keys, platforms: binding.platforms);

/// Whether [a] and [b] are the same binding.
bool sameBinding(KeyBinding a, KeyBinding b) =>
    a.keys == b.keys && setEquals(a.platforms.toSet(), b.platforms.toSet());

/// The systems [binding] is only for, as people say them ("Windows and
/// Linux"); empty when it's for all.
String platformsLabel(KeyBinding binding) {
  final names = [
    for (final platform in binding.platforms)
      switch (platform) {
        'macos' => 'Mac',
        'windows' => 'Windows',
        'linux' => 'Linux',
        'ipados' => 'iPad',
        _ => platform,
      },
  ];
  if (names.length <= 1) return names.join();
  return '${names.sublist(0, names.length - 1).join(', ')} and ${names.last}';
}
