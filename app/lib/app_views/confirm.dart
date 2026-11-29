// Asking before an app's view does something it can't undo: a Button's or
// a menu option's `confirm`, which Claktory shows and the app's view can't
// draw over, skip or reword as Claktory's own.

import 'package:flutter/widgets.dart';

import '../controls.dart' show showModal;
import '../forms.dart' show FormFrame;
import '../identity.dart' show isPhoneLayout;
import '../mobile/presentation.dart' show SheetAction, showActions;
import '../visible_codes.dart';

/// What a confirm asks: [title], an optional [body], and [label] on the
/// button that goes ahead.
typedef AppConfirm = ({String title, String body, String label});

/// The words under a confirm's own, saying which app asks.
String appConfirmSource(String appName) =>
    appName.isEmpty ? 'An app asks this.' : 'The $appName app asks this.';

/// Asks [confirm] for the app named [appName], [danger] when it removes or
/// destroys something. True to go ahead.
Future<bool> confirmAppAction(
  BuildContext context,
  AppConfirm confirm, {
  required String appName,
  required bool danger,
}) async {
  String line(String s) => visibleCodes(s.replaceAll(RegExp(r'\s+'), ' '));
  final title = line(confirm.title);
  final label = line(confirm.label);
  final body = [
    if (confirm.body.trim().isNotEmpty) visibleCodes(confirm.body.trim()),
    appConfirmSource(visibleCodes(appName)),
  ].join('\n\n');
  if (isPhoneLayout(context)) {
    return await showActions<bool>(
          context,
          title: title,
          message: body,
          actions: [SheetAction(label, true, destructive: danger)],
        ) ??
        false;
  }
  var yes = false;
  await showModal(
    context,
    (context, close) => FormFrame(
      title: title,
      body: body,
      fields: const [],
      error: null,
      submitLabel: label,
      onSubmit: () {
        yes = true;
        close();
      },
      onCancel: close,
    ),
  );
  return yes;
}
