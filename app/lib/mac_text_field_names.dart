import 'dart:ui' show Tristate;

import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';

/// A text field in the semantics tree: where the engine puts it, in the
/// view's physical pixels from its top left, its name, and whether it has
/// the keyboard.
typedef NamedTextField = ({Rect rect, String name, bool focused});

/// Every text field under [root] with a name (its label, else its hint),
/// placed as the engine places it: each node's rect through its own
/// transform and its ancestors'.
List<NamedTextField> namedTextFields(SemanticsNode root) {
  final found = <NamedTextField>[];
  void visit(SemanticsNode node, Matrix4 above) {
    final transform = node.transform == null
        ? above
        : above.multiplied(node.transform!);
    final data = node.getSemanticsData();
    if (data.flagsCollection.isTextField) {
      final name = data.label.trim().isNotEmpty ? data.label : data.hint;
      if (name.trim().isNotEmpty) {
        found.add((
          rect: MatrixUtils.transformRect(transform, node.rect),
          name: name.trim(),
          focused: data.flagsCollection.isFocused == Tristate.isTrue,
        ));
      }
    }
    node.visitChildren((child) {
      visit(child, transform);
      return true;
    });
  }

  visit(root, Matrix4.identity());
  return found;
}

/// VoiceOver on a Mac reads a Flutter text field as the AppKit field the
/// engine keeps for it, and the one being typed in as the engine's text
/// input view, neither of which the engine names: "text field", never
/// "Search". While a screen reader is on, the text fields' names, places
/// and focus go to the Mac app after each frame that changes them, and it
/// names those views from them (TextFieldNames.swift).
abstract final class MacTextFieldNames {
  static const channel = MethodChannel('factory/text-field-names');

  static var _started = false;
  static List<Object> _sent = const [];

  static void start() {
    if (_started || kIsWeb || defaultTargetPlatform != TargetPlatform.macOS) {
      return;
    }
    _started = true;
    SchedulerBinding.instance.addPersistentFrameCallback((_) {
      if (!SemanticsBinding.instance.semanticsEnabled) return;
      SchedulerBinding.instance.addPostFrameCallback((_) => _send());
    });
  }

  static void _send() {
    final fields = <NamedTextField>[
      for (final view in RendererBinding.instance.renderViews)
        if (view.owner?.semanticsOwner?.rootSemanticsNode case final root?)
          ...namedTextFields(root),
    ];
    final message = <Object>[
      for (final field in fields) ...[
        field.rect.left,
        field.rect.top,
        field.rect.width,
        field.rect.height,
        field.name,
        field.focused,
      ],
    ];
    if (listEquals(message, _sent)) return;
    _sent = message;
    channel.invokeMethod<void>('names', message).catchError((Object _) {});
  }
}
